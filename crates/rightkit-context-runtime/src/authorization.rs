//! Native-path authorization gate. Historical behavior was previously mirrored
//! by the retired MCP JS tree; Rust now owns authority, registry & binding checks.
//!
//! MBR-002 / SN-NODE-02 monotone effective authority: effective privilege is the
//! minimum (intersection) of the installation, caller, target, child-grant, and
//! task/session authorities. No downstream call may recover authority from the
//! target binding alone.
//!
//! Bearer transport authenticates the channel, never the scope. A self-declared
//! `repositoryId`/`scopeId` is a claim verified against the installation
//! registry — the same `project-registry.json` the JS surface enrolls into
//! (`RIGHTKIT_CONTEXT_PROJECT_REGISTRY` overrides the default
//! `APPDATA|HOME/Cortex/project-registry.json` path, mirroring
//! `defaultRegistryPath()`).
//!
//! Gate order (pending §15): installation grant → repository scope chain →
//! caller/target binding → authority level (monotone minimum) → cross-root
//! denial → validity interval/revocation. Every failure is a typed
//! [`AuthorizationDenial`] naming the failed gate — never silent scope widening,
//! never downgrade-and-continue.

use rightkit_memory_store::scope::{CallerScopeV1, ScopeDescriptorV1, VisibilityFilter};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Installation-authority ceiling (mcp/server.mjs `INSTALLATION_AUTHORITY_LEVEL`):
/// until a per-installation policy exists, the platform admission cap is
/// write-proposed so it never caps a legitimate caller below its own declared
/// level, while still bounding an over-privileged registry claim.
pub const INSTALLATION_AUTHORITY_LEVEL: AuthorityLevel = AuthorityLevel::WriteProposed;

/// Versioned request-envelope identity for the §15 gate. Bumped only when
/// [`AuthorizationRequest`] changes wire meaning.
pub const AUTHORIZATION_REQUEST_SCHEMA_VERSION: &str = "membrane.authorization-request.v1";

const RUNTIME_MANIFEST_RELATIVE: &str = "tools/lib/memory/runtime.json";
const RUNTIME_SERVICE_ID: &str = "membrane-local-v1";

/// Monotone authority levels (`LEVEL_RANK`). The order is
/// the rank: a higher variant is strictly more authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum AuthorityLevel {
    #[serde(rename = "read-only")]
    ReadOnly,
    #[serde(rename = "write-proposed")]
    WriteProposed,
    #[serde(rename = "write-trusted")]
    WriteTrusted,
    #[serde(rename = "admin")]
    Admin,
}

impl AuthorityLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WriteProposed => "write-proposed",
            Self::WriteTrusted => "write-trusted",
            Self::Admin => "admin",
        }
    }

    /// Total order rank (`levelRank`). Unknown spellings never guess: the
    /// caller maps the JS `unknown_authority_level:<level>` refusal into a
    /// typed denial at the authority-level gate. Spellings compare exactly,
    /// like the JS `LEVEL_RANK` membership check.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "read-only" => Ok(Self::ReadOnly),
            "write-proposed" => Ok(Self::WriteProposed),
            "write-trusted" => Ok(Self::WriteTrusted),
            "admin" => Ok(Self::Admin),
            other => Err(format!("unknown_authority_level:{other}")),
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::ReadOnly => 0,
            Self::WriteProposed => 1,
            Self::WriteTrusted => 2,
            Self::Admin => 3,
        }
    }
}

/// The named gates of `AuthorizationGateV1`, in execution order (§15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AuthorizationGate {
    InstallationGrant,
    RepositoryScopeChain,
    CallerTargetBinding,
    AuthorityLevel,
    CrossRootDenial,
    ValidityRevocation,
}

impl AuthorizationGate {
    /// Stable error code surfaced to the caller; the failed gate is always named.
    pub fn code(self) -> &'static str {
        match self {
            Self::InstallationGrant => "installation_grant_denied",
            Self::RepositoryScopeChain => "repository_scope_chain_denied",
            Self::CallerTargetBinding => "caller_scope_binding_denied",
            Self::AuthorityLevel => "caller_not_authorized",
            Self::CrossRootDenial => "cross_root_binding_denied",
            Self::ValidityRevocation => "authorization_revoked",
        }
    }
}

/// Typed authorization refusal. Never silenced, never downgraded: callers must
/// surface `code` (and the gate it names) to the wire.
#[derive(Debug, Clone, thiserror::Error)]
#[error("authorization denied at {gate:?}: {detail}")]
pub struct AuthorizationDenial {
    gate: AuthorizationGate,
    detail: String,
}

impl AuthorizationDenial {
    fn new(gate: AuthorizationGate, detail: impl Into<String>) -> Self {
        Self {
            gate,
            detail: detail.into(),
        }
    }

    pub fn gate(&self) -> AuthorizationGate {
        self.gate
    }

    pub fn code(&self) -> &'static str {
        self.gate.code()
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// The one-line refusal a pull surface carries to its caller:
    /// `authorization_denied:<gate code>:<detail>`.
    pub fn refusal(&self) -> String {
        format!("{PULL_REFUSAL_PREFIX}{}:{}", self.code(), self.detail)
    }
}

/// Prefix of a pull refusal produced by an authorization denial. A pull error that starts with
/// it is an answered denial, never a transient failure to retry on another path.
pub const PULL_REFUSAL_PREFIX: &str = "authorization_denied:";

/// The resident answer code that carries such a refusal (`PULL_REFUSAL_PREFIX` without its colon).
pub const PULL_REFUSAL_CODE: &str = "authorization_denied";

/// One enrolled repository binding — the Rust mirror of a JS project-registry
/// entry (`mcp/project-registry.mjs publicBinding`).
#[derive(Debug, Clone, Serialize)]
pub struct RepositoryBindingV1 {
    pub root: String,
    pub repository_id: String,
    pub scope_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_descriptor: Option<Value>,
    pub child_repository_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant_level: Option<AuthorityLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_generation: Option<u64>,
    pub revoked_token_generations: Vec<u64>,
    /// Optional token-grant validity bounds. Missing bounds are unbounded, not
    /// expired; the values remain raw so the gate can type malformed evidence
    /// as a Gate 6 denial instead of laundering it into an installation miss.
    pub not_before: Option<Value>,
    pub not_after: Option<Value>,
}

/// The installation registry: every repository binding enrolled on this
/// installation. Loading is fail-closed — a malformed registry is an
/// installation-grant denial, never an empty allow-all.
#[derive(Debug, Clone, Default)]
pub struct InstallationRegistryV1 {
    bindings: Vec<RepositoryBindingV1>,
}

impl InstallationRegistryV1 {
    pub fn bindings(&self) -> &[RepositoryBindingV1] {
        &self.bindings
    }

    fn binding_for_root(&self, root: &str) -> Option<&RepositoryBindingV1> {
        self.bindings
            .iter()
            .find(|binding| binding.root == root || paths_equal_loose(&binding.root, root))
    }

    fn binding_for_repository(&self, repository_id: &str) -> Option<&RepositoryBindingV1> {
        self.bindings
            .iter()
            .find(|binding| binding.repository_id == repository_id)
    }
}

/// Root-key comparison with the same effective tolerance the JS registry has
/// after `realpath`: the Windows canonical-device prefix is inert, and Windows
/// paths compare case-insensitively.
fn paths_equal_loose(left: &str, right: &str) -> bool {
    let strip = |value: &str| {
        let value = value.strip_prefix(r"\\?\").unwrap_or(value);
        let value = if cfg!(windows) {
            value.replace('/', "\\")
        } else {
            value.to_owned()
        };
        value.trim_end_matches(['\\', '/']).to_owned()
    };
    let (left, right) = (strip(left), strip(right));
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

pub(crate) const PROFILES_DIR: &str = "ClaudeProfiles";

/// What the host decides about reading its registry. The default is the strict one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryRules {
    /// Deny a read while a profile's registry holds bindings the account registry lacks.
    pub refuse_orphaned_profile: bool,
}
impl Default for RegistryRules {
    fn default() -> Self {
        Self {
            refuse_orphaned_profile: true,
        }
    }
}
static REGISTRY_RULES: std::sync::OnceLock<RegistryRules> = std::sync::OnceLock::new();
/// Set the host's registry rules for this process, before the first read. The first call wins;
/// `false` means other rules were already in place.
pub fn install_registry_rules(rules: RegistryRules) -> bool {
    *REGISTRY_RULES.get_or_init(|| rules) == rules
}
/// Registry path resolution mirroring `mcp/project-registry.mjs
/// defaultRegistryPath`: `RIGHTKIT_CONTEXT_PROJECT_REGISTRY` overrides, else
/// `APPDATA` (Windows) or `HOME` + `Cortex/project-registry.json`, both read
/// profile-aware so a process started from a `ClaudeProfiles/<name>` shell
/// still uses the account's own folders (pulse#364).
pub fn default_registry_path() -> Option<PathBuf> {
    if let Some(path) = crate::qa_env::project_registry() {
        return Some(PathBuf::from(path));
    }
    let base = rightkit_fs::profile_home::profile_aware_env_var("APPDATA", PROFILES_DIR)
        .or_else(|| rightkit_fs::profile_home::profile_aware_env_var("HOME", PROFILES_DIR))?;
    Some(
        PathBuf::from(base)
            .join("Cortex")
            .join("project-registry.json"),
    )
}

/// The registry path read from the raw `APPDATA`/`HOME`, as before pulse#364:
/// inside a `ClaudeProfiles/<name>` shell it is the profile's own copy.
fn profile_registry_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("HOME"))?;
    Some(
        PathBuf::from(base)
            .join("Cortex")
            .join("project-registry.json"),
    )
}

/// Live filesystem re-derivation, never a trusted stored snapshot: the registry
/// is read on every authorization so a rotated or revoked binding takes effect
/// immediately (mcp/server.mjs `authorize` reads `bindingFor` per request).
///
/// A missing registry file is the JS `ENOENT → empty bindings` case; a
/// malformed one fails closed as an installation-grant denial. A profile copy
/// holding bindings the account registry lacks also fails closed
/// (`profile_registry_orphaned`), naming both files, unless the host's [`RegistryRules`]
/// say otherwise.
pub fn load_installation_registry() -> Result<InstallationRegistryV1, AuthorizationDenial> {
    let Some(path) = default_registry_path() else {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::InstallationGrant,
            "installation registry path is unresolvable: no APPDATA/HOME base",
        ));
    };
    let registry = read_registry_file(&path)?.unwrap_or_default();
    if REGISTRY_RULES
        .get()
        .copied()
        .unwrap_or_default()
        .refuse_orphaned_profile
    {
        refuse_orphaned_profile_registry(&path, &registry)?;
    }
    Ok(registry)
}

/// The reader's orphan rule applied to a registry value a writer is about to store at
/// `account_path`: the same `profile_registry_orphaned` denial, and the same skip under the QA
/// registry override.
pub fn refuse_orphaning_registry_write(
    account_path: &Path,
    proposed: &Value,
) -> Result<(), AuthorizationDenial> {
    let registry = parse_registry(proposed, account_path)?;
    refuse_orphaned_profile_registry(account_path, &registry)
}

fn refuse_orphaned_profile_registry(
    account_path: &Path,
    account: &InstallationRegistryV1,
) -> Result<(), AuthorizationDenial> {
    if crate::qa_env::project_registry().is_some() {
        return Ok(());
    }
    let Some(profile_path) = profile_registry_path().filter(|path| path != account_path) else {
        return Ok(());
    };
    let Some(profile) = read_registry_file(&profile_path)? else {
        return Ok(());
    };
    let orphaned: Vec<&str> = profile
        .bindings
        .iter()
        .filter(|binding| {
            !account.bindings.iter().any(|held| {
                held.repository_id == binding.repository_id
                    && (held.root == binding.root || paths_equal_loose(&held.root, &binding.root))
            })
        })
        .map(|binding| binding.root.as_str())
        .collect();
    if orphaned.is_empty() {
        return Ok(());
    }
    Err(AuthorizationDenial::new(
        AuthorizationGate::InstallationGrant,
        format!(
            "profile_registry_orphaned: profile registry {} holds {} binding(s) missing from account registry {} ({}); move them into the account registry, then remove the profile registry",
            profile_path.display(),
            orphaned.len(),
            account_path.display(),
            orphaned.join(", ")
        ),
    ))
}

fn read_registry_file(path: &Path) -> Result<Option<InstallationRegistryV1>, AuthorizationDenial> {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => {
            return Err(AuthorizationDenial::new(
                AuthorizationGate::InstallationGrant,
                format!("registry unavailable {}: {error}", path.display()),
            ));
        }
    };
    let value: Value = serde_json::from_slice(&raw).map_err(|error| {
        AuthorizationDenial::new(
            AuthorizationGate::InstallationGrant,
            format!("registry unavailable {}: {error}", path.display()),
        )
    })?;
    parse_registry(&value, path).map(Some)
}

fn parse_registry(
    value: &Value,
    path: &Path,
) -> Result<InstallationRegistryV1, AuthorizationDenial> {
    let deny = |detail: String| {
        AuthorizationDenial::new(
            AuthorizationGate::InstallationGrant,
            format!("registry {} is malformed: {detail}", path.display()),
        )
    };
    let schema_version = value.get("schema_version").and_then(Value::as_u64);
    if !matches!(schema_version, Some(1) | Some(2)) {
        return Err(deny("schema_version must be 1 or 2".into()));
    }
    let Some(bindings) = value.get("bindings").and_then(Value::as_object) else {
        return Err(deny("bindings must be an object".into()));
    };
    let mut parsed = Vec::with_capacity(bindings.len());
    for (root, binding) in bindings {
        if root.trim().is_empty() {
            return Err(deny("registry root is malformed".into()));
        }
        parsed.push(parse_binding(root, binding).map_err(deny)?);
    }
    Ok(InstallationRegistryV1 { bindings: parsed })
}

fn parse_binding(root: &str, binding: &Value) -> Result<RepositoryBindingV1, String> {
    let object = binding
        .as_object()
        .ok_or_else(|| "binding must be an object".to_string())?;
    let mut repository_id = None;
    let mut scope_id = None;
    for key in ["repository_id", "scope_id"] {
        let value = object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("binding {key} is required"))?;
        if key == "repository_id" {
            repository_id = Some(value.to_owned());
        } else {
            scope_id = Some(value.to_owned());
        }
    }
    let scope_descriptor = object
        .get("scope_descriptor")
        .cloned()
        .filter(Value::is_object);
    let grant_policy = object.get("grant_policy");
    let grant_level = match grant_policy.and_then(|policy| policy.get("level")) {
        None | Some(Value::Null) => None,
        Some(Value::String(level)) => Some(
            AuthorityLevel::parse(level)
                .map_err(|_| format!("grant_policy.level is invalid: {level}"))?,
        ),
        Some(_) => return Err("grant_policy.level must be a string".into()),
    };
    let child_repository_ids =
        match grant_policy.and_then(|policy| policy.get("child_repository_ids")) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(values)) => values
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "child_repository_ids must contain strings".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err("child_repository_ids must be an array".into()),
        };
    let token_grant = object.get("token_grant").filter(|grant| grant.is_object());
    let validity = object
        .get("validity")
        .or_else(|| object.get("validity_interval"))
        .or_else(|| {
            grant_policy.and_then(|policy| {
                policy
                    .get("validity")
                    .or_else(|| policy.get("validity_interval"))
            })
        })
        .filter(|value| value.is_object());
    let token_validity = token_grant
        .and_then(|grant| {
            grant
                .get("validity")
                .or_else(|| grant.get("validity_interval"))
        })
        .filter(|value| value.is_object());
    let interval_value = |key: &str, camel: &str| {
        token_grant
            .and_then(|grant| grant.get(key).or_else(|| grant.get(camel)))
            .or_else(|| {
                token_validity.and_then(|value| value.get(key).or_else(|| value.get(camel)))
            })
            .or_else(|| validity.and_then(|value| value.get(key).or_else(|| value.get(camel))))
            .or_else(|| object.get(key).or_else(|| object.get(camel)))
            .cloned()
    };
    let not_before = interval_value("not_before", "notBefore");
    let not_after = interval_value("not_after", "notAfter");
    let token_generation = match token_grant.and_then(|grant| grant.get("generation")) {
        None => None,
        Some(Value::Number(generation)) => {
            let generation = generation
                .as_u64()
                .filter(|generation| *generation >= 1)
                .ok_or_else(|| "token_grant generation is invalid".to_string())?;
            Some(generation)
        }
        Some(_) => return Err("token_grant generation is invalid".into()),
    };
    let revoked_token_generations =
        match token_grant.and_then(|grant| grant.get("revoked_generations")) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(values)) => values
                .iter()
                .map(|value| {
                    value
                        .as_u64()
                        .filter(|generation| *generation >= 1)
                        .ok_or_else(|| "token_grant revocations are invalid".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err("token_grant revocations are invalid".into()),
        };
    if let Some(generation) = token_generation {
        if revoked_token_generations
            .iter()
            .any(|revoked| *revoked > generation)
        {
            return Err("token_grant revocations are invalid".into());
        }
    }
    if let Some(issued_at) = token_grant.and_then(|grant| grant.get("issued_at")) {
        if issued_at.as_str().unwrap_or("").trim().is_empty() {
            return Err("token_grant issued_at is required".into());
        }
    }
    Ok(RepositoryBindingV1 {
        root: root.to_owned(),
        repository_id: repository_id.expect("validated above"),
        scope_id: scope_id.expect("validated above"),
        scope_descriptor,
        child_repository_ids,
        grant_level,
        token_generation,
        revoked_token_generations,
        not_before,
        not_after,
    })
}

/// Stable-key canonical JSON comparison of scope descriptors
/// (mcp/server.mjs `stableDescriptor`/`sameDescriptor`): key order never
/// changes identity.
fn same_descriptor(left: &Value, right: &Value) -> bool {
    fn stable(value: &Value) -> String {
        match value {
            Value::Array(values) => {
                let inner: Vec<String> = values.iter().map(stable).collect();
                format!("[{}]", inner.join(","))
            }
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                // `format!("{key:?}")` is the infallible quoted-key form; the
                // comparison only needs a stable bijection, not valid JSON.
                let inner: Vec<String> = keys
                    .into_iter()
                    .map(|key| format!("{key:?}:{}", stable(&map[key])))
                    .collect();
                format!("{{{}}}", inner.join(","))
            }
            other => other.to_string(),
        }
    }
    stable(left) == stable(right)
}

fn validity_millis(value: &Value) -> Option<i128> {
    if let Some(value) = value.as_i64() {
        return Some(value as i128);
    }
    let text = value.as_str()?.trim();
    if let Ok(value) = text.parse::<i128>() {
        return Some(value);
    }
    parse_rfc3339_millis(text)
}

/// Small dependency-free RFC3339 parser for registry validity bounds. Numeric
/// values are Unix milliseconds; absent values are deliberately not passed here.
fn parse_rfc3339_millis(value: &str) -> Option<i128> {
    let (date, time_zone) = value.split_once('T')?;
    let (time, offset_minutes) = if let Some(time) = time_zone.strip_suffix('Z') {
        (time, 0i128)
    } else {
        let sign_at = time_zone.rfind(['+', '-'])?;
        let (time, offset) = time_zone.split_at(sign_at);
        let sign = if offset.starts_with('-') {
            -1i128
        } else {
            1i128
        };
        let (hours, minutes) = offset[1..].split_once(':')?;
        (
            time,
            sign * (hours.parse::<i128>().ok()? * 60 + minutes.parse::<i128>().ok()?),
        )
    };
    let (year, month_day) = date.split_once('-')?;
    let (month, day) = month_day.split_once('-')?;
    let (hour, minute_second) = time.split_once(':')?;
    let (minute, second_fraction) = minute_second.split_once(':')?;
    let (second, fraction) = second_fraction
        .split_once('.')
        .unwrap_or((second_fraction, "0"));
    let year = year.parse::<i128>().ok()?;
    let month = month.parse::<i128>().ok()?;
    let day = day.parse::<i128>().ok()?;
    let hour = hour.parse::<i128>().ok()?;
    let minute = minute.parse::<i128>().ok()?;
    let second = second.parse::<i128>().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = i128::from(rightkit_time::days_from_civil(
        i64::try_from(year).ok()?,
        month as u32,
        day as u32,
    ));
    let fraction_millis = if fraction == "0" {
        0
    } else {
        let digits = fraction.chars().take(3).collect::<String>();
        digits.parse::<i128>().ok()? * 10i128.pow(3u32.saturating_sub(digits.len() as u32))
    };
    Some(
        (((days * 24 + hour) * 60 + minute - offset_minutes) * 60 + second) * 1000
            + fraction_millis,
    )
}

fn check_validity(binding: &RepositoryBindingV1, label: &str) -> Result<(), AuthorizationDenial> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            AuthorizationDenial::new(AuthorizationGate::ValidityRevocation, error.to_string())
        })?
        .as_millis() as i128;
    let before = match &binding.not_before {
        None => None,
        Some(value) => Some(validity_millis(value).ok_or_else(|| {
            AuthorizationDenial::new(
                AuthorizationGate::ValidityRevocation,
                format!("{label} validity not-before is invalid"),
            )
        })?),
    };
    let after = match &binding.not_after {
        None => None,
        Some(value) => Some(validity_millis(value).ok_or_else(|| {
            AuthorizationDenial::new(
                AuthorizationGate::ValidityRevocation,
                format!("{label} validity not-after is invalid"),
            )
        })?),
    };
    if before.is_some_and(|value| now < value) {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::ValidityRevocation,
            format!("{label} grant is not yet valid"),
        ));
    }
    if after.is_some_and(|value| now >= value) {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::ValidityRevocation,
            format!("{label} grant validity interval has expired"),
        ));
    }
    Ok(())
}

fn caller_descriptor(scope_id: &str, declared: Option<&Value>) -> Value {
    declared
        .cloned()
        .unwrap_or_else(|| serde_json::json!({"kind": "filesystem", "path": scope_id}))
}

fn binding_descriptor(binding: &RepositoryBindingV1) -> Value {
    binding
        .scope_descriptor
        .clone()
        .unwrap_or_else(|| serde_json::json!({"kind": "filesystem", "path": binding.scope_id}))
}

/// Everything the gate needs for one repository-scoped native request.
#[derive(Debug, Clone)]
pub struct AuthorizationRequest<'a> {
    pub caller_root: &'a str,
    pub caller_repository_id: &'a str,
    pub caller_scope_id: &'a str,
    pub caller_scope_descriptor: Option<&'a Value>,
    /// Declared target repository. On the native single-repo path this is the
    /// caller's own `repositoryId`; a distinct value reaches a granted child.
    pub target_repository: &'a str,
    /// Explicit task/session authority carried on the envelope. Absent means
    /// the caller's own persisted level is the task authority
    /// (`mcp/server.mjs effectiveAuthorityFor`, lines 192-201, used by the
    /// direct `authorize` path at line ~250) so an absent grant never
    /// cold-caps legitimate same-root work below the caller's persisted
    /// level. The workspace fan-out primitive [`can_reach_target`] applies a
    /// different, explicit read-only clamp — see its doc comment for the
    /// `mcp/authorization.mjs` source it mirrors.
    pub task_grant_level: Option<&'a str>,
    /// Operation action name (`context`, `source_read`, `checkpoint`, …) using
    /// the JS surface's action vocabulary.
    pub action: &'a str,
}

/// The authorized outcome of one gate pass.
#[derive(Debug, Clone, Serialize)]
pub struct AuthorizationDecisionV1 {
    pub effective_level: AuthorityLevel,
    pub caller_repository_id: String,
    pub target_repository_id: String,
    pub same_root: bool,
    pub granted_child: bool,
}

/// Read actions admit at `read-only`; every mutating action requires at least
/// `write-proposed` (`READ_ACTIONS` + `permitsLevel`).
pub fn is_read_action(action: &str) -> bool {
    matches!(
        action,
        "context"
            | "source_read"
            | "checkpoint_load"
            | "working_context_load"
            | "temporal_fact_query"
            | "scratchpad_load"
            | "system_status"
    )
}

/// Monotone minimum of the provided authorities. Absent (None) slots are
/// skipped; an all-absent intersection is the fail-closed `read-only`
/// (native `intersect_authority`).
pub fn intersect_authority(levels: &[Option<AuthorityLevel>]) -> AuthorityLevel {
    levels
        .iter()
        .flatten()
        .min()
        .copied()
        .unwrap_or(AuthorityLevel::ReadOnly)
}

pub fn permits_level(level: AuthorityLevel, action: &str) -> bool {
    if is_read_action(action) {
        level.rank() >= AuthorityLevel::ReadOnly.rank()
    } else {
        level.rank() >= AuthorityLevel::WriteProposed.rank()
    }
}

/// Run the full `AuthorizationGateV1` sequence for one request.
pub fn authorize(
    request: &AuthorizationRequest<'_>,
) -> Result<AuthorizationDecisionV1, AuthorizationDenial> {
    // Gate 1 — installation grant: the installation registry must load and
    // validate; its (write-proposed) authority ceiling participates below.
    let registry = load_installation_registry()?;
    authorize_in_registry(&registry, request)
}

/// Gates 2-6 against one already-loaded, already-validated registry read, so a
/// caller that also needs the binding authorizes and reads the same snapshot.
fn authorize_in_registry(
    registry: &InstallationRegistryV1,
    request: &AuthorizationRequest<'_>,
) -> Result<AuthorizationDecisionV1, AuthorizationDenial> {
    let installation_level = Some(INSTALLATION_AUTHORITY_LEVEL);

    // Gate 2 — repository scope chain: caller root and target repository must
    // both resolve to enrolled bindings on this installation.
    let caller_binding = registry
        .binding_for_root(request.caller_root)
        .ok_or_else(|| {
            AuthorizationDenial::new(
                AuthorizationGate::RepositoryScopeChain,
                format!(
                    "caller root {} is not enrolled in the installation registry",
                    request.caller_root
                ),
            )
        })?;
    let target_binding = if registry
        .binding_for_root(request.target_repository)
        .is_some_and(|binding| paths_equal_loose(&binding.root, &caller_binding.root))
    {
        // The target was declared as the caller's own root path.
        caller_binding
    } else if request.target_repository == caller_binding.repository_id {
        caller_binding
    } else {
        registry
            .binding_for_repository(request.target_repository)
            .ok_or_else(|| {
                AuthorizationDenial::new(
                    AuthorizationGate::RepositoryScopeChain,
                    format!(
                        "target repository {} is not enrolled in the installation registry",
                        request.target_repository
                    ),
                )
            })?
    };
    let same_root = caller_binding.root == target_binding.root;
    let granted_child = !same_root && has_explicit_child_grant(caller_binding, target_binding);

    // Gate 3 — caller/target binding: the caller must accurately self-report
    // ITS OWN identity, checked against the caller's persisted registry entry,
    // not the target's.
    let declared_descriptor =
        caller_descriptor(request.caller_scope_id, request.caller_scope_descriptor);
    let identity_matches = request.caller_repository_id == caller_binding.repository_id
        && request.caller_scope_id == caller_binding.scope_id
        && same_descriptor(&declared_descriptor, &binding_descriptor(caller_binding));
    if !identity_matches {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::CallerTargetBinding,
            format!(
                "caller identity ({}, {}) does not match the installation registry binding for {}; expected ({}, {}) with scope descriptor {}; registry {}",
                request.caller_repository_id,
                request.caller_scope_id,
                request.caller_root,
                caller_binding.repository_id,
                caller_binding.scope_id,
                binding_descriptor(caller_binding),
                default_registry_path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default()
            ),
        ));
    }

    // Gate 4 — authority level (monotone minimum): installation × caller ×
    // target × child-grant × task/session. An unknown level spelling is a
    // denial, never a guess.
    //
    // Gate order (pending doc §15): authority level runs BEFORE cross-root
    // denial (Gate 5), deliberately preserving native gate semantics
    // `authorizeTarget`, which checks cross-root first. The divergence changes
    // only which gate name a denial reports — a request that is both
    // cross-root-ungranted and under-privileged denies at AuthorityLevel here
    // where the JS surface reports cross_root_binding_denied. Both orders
    // deny; neither widens access.
    let parse_level = |value: Option<&str>, source: &str| {
        value
            .map(AuthorityLevel::parse)
            .transpose()
            .map_err(|detail| {
                AuthorizationDenial::new(
                    AuthorizationGate::AuthorityLevel,
                    format!("{source}: {detail}"),
                )
            })
    };
    // Registry-sourced levels were validated at load; only the task grant
    // arrives on the wire and needs its spelling checked here.
    let caller_level = caller_binding
        .grant_level
        .unwrap_or(AuthorityLevel::ReadOnly);
    let target_level = target_binding
        .grant_level
        .unwrap_or(AuthorityLevel::ReadOnly);
    let task_grant = parse_level(request.task_grant_level, "taskGrantLevel")?;
    let child_grant_slot = if same_root {
        Some(AuthorityLevel::Admin)
    } else if granted_child {
        Some(target_level)
    } else {
        Some(AuthorityLevel::ReadOnly)
    };
    let effective_level = intersect_authority(&[
        installation_level,
        Some(caller_level),
        Some(target_level),
        child_grant_slot,
        // DIRECT-path task authority (mcp/server.mjs effectiveAuthorityFor,
        // lines 192-201): an absent envelope grant falls back to the caller's
        // own persisted level so legitimate same-root work is never cold-capped
        // below it. This is deliberately NOT the fan-out default — the
        // workspace fan-out clamps to read-only instead (see
        // can_reach_target). Falling back to caller_level is safe as a default
        // because the caller level itself is already an intersection input.
        task_grant.or(Some(caller_level)),
    ]);
    if !permits_level(effective_level, request.action) {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::AuthorityLevel,
            format!(
                "effective authority {} may not perform {} on {}",
                effective_level.as_str(),
                request.action,
                target_binding.repository_id
            ),
        ));
    }

    // Gate 5 — cross-root denial: a distinct-root call is reachable only when
    // the caller's persisted grant names the target AND the live filesystem
    // agrees the target is a child of that workspace (the catalog-agreement
    // re-derivation of mcp/repository-catalog.mjs hasExplicitChildGrant).
    if !same_root && !granted_child {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::CrossRootDenial,
            format!(
                "caller root {} has no explicit child grant for {}",
                caller_binding.root, target_binding.root
            ),
        ));
    }

    // Gate 6 — validity interval/revocation: absent bounds are unbounded;
    // present bounds and token generations are checked without changing the
    // shared gate identity or the six-gate order.
    check_validity(target_binding, "target")?;
    check_validity(caller_binding, "caller")?;
    if let Some(generation) = target_binding.token_generation {
        if target_binding
            .revoked_token_generations
            .contains(&generation)
        {
            return Err(AuthorizationDenial::new(
                AuthorizationGate::ValidityRevocation,
                format!("target binding token generation {generation} is revoked"),
            ));
        }
    }
    if let Some(generation) = caller_binding.token_generation {
        if caller_binding
            .revoked_token_generations
            .contains(&generation)
        {
            return Err(AuthorizationDenial::new(
                AuthorizationGate::ValidityRevocation,
                format!("caller binding token generation {generation} is revoked"),
            ));
        }
    }

    Ok(AuthorizationDecisionV1 {
        effective_level,
        caller_repository_id: caller_binding.repository_id.clone(),
        target_repository_id: target_binding.repository_id.clone(),
        same_root,
        granted_child,
    })
}

/// What one validated registry read says about a read from a caller root.
#[derive(Debug, Clone, PartialEq)]
pub enum ContextReadScope {
    /// The registry is healthy and holds no binding for the root. Nothing is
    /// authorized or denied here: the caller keeps its existing unenrolled
    /// behavior (no binding-derived scope).
    Unenrolled,
    /// The root's own binding passed every gate for a read-only `context`
    /// action. `scope_descriptor` is the binding's full descriptor (virtual
    /// parents and global inheritance included), never a bare scope id.
    Enrolled {
        repository_id: String,
        scope_descriptor: Value,
    },
}

/// Authorize a read-only `context` pull for `caller_root` against the
/// installation registry, in one registry read. The caller identity is the
/// root's own binding (a CLI caller can only name its root), the task grant is
/// clamped to `read-only` like every fan-out read, and any unreadable,
/// malformed, mismatched, cross-root or revoked state is a typed denial —
/// never a fallback to another scope.
pub fn authorize_context_read(caller_root: &str) -> Result<ContextReadScope, AuthorizationDenial> {
    let registry = load_installation_registry()?;
    let Some(binding) = registry.binding_for_root(caller_root) else {
        return Ok(ContextReadScope::Unenrolled);
    };
    authorize_in_registry(
        &registry,
        &AuthorizationRequest {
            caller_root,
            caller_repository_id: &binding.repository_id,
            caller_scope_id: &binding.scope_id,
            caller_scope_descriptor: binding.scope_descriptor.as_ref(),
            target_repository: &binding.repository_id,
            task_grant_level: Some("read-only"),
            action: "context",
        },
    )?;
    Ok(ContextReadScope::Enrolled {
        repository_id: binding.repository_id.clone(),
        scope_descriptor: binding_descriptor(binding),
    })
}

/// Diagnostic identity adds the target root carried by the diagnostic
/// envelope to the same gate pass. The repository id is still resolved from
/// the installation registry; projectRoot is never accepted as authority.
pub fn authorize_diagnostic(
    request: &AuthorizationRequest<'_>,
    project_root: &str,
) -> Result<AuthorizationDecisionV1, AuthorizationDenial> {
    let decision = authorize(request)?;
    let registry = load_installation_registry()?;
    let target = registry
        .binding_for_repository(&decision.target_repository_id)
        .ok_or_else(|| {
            AuthorizationDenial::new(
                AuthorizationGate::RepositoryScopeChain,
                format!(
                    "target repository {} is not enrolled",
                    decision.target_repository_id
                ),
            )
        })?;
    if !paths_equal_loose(&target.root, project_root) {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::CallerTargetBinding,
            format!(
                "diagnostic project root {project_root} does not match verified target root {}",
                target.root
            ),
        ));
    }
    Ok(decision)
}

/// Compatibility envelope for existing diagnostic callers that predate the
/// explicit `caller` object. It still treats repoId/projectRoot as claims and
/// derives the scope only from the enrolled registry binding; it never grants
/// from bearer possession or from the claim itself.
pub fn authorize_diagnostic_identity(
    repository_id: &str,
    project_root: Option<&str>,
    task_grant_level: Option<&str>,
    action: &str,
) -> Result<AuthorizationDecisionV1, AuthorizationDenial> {
    let registry = load_installation_registry()?;
    let target = registry
        .binding_for_repository(repository_id)
        .ok_or_else(|| {
            AuthorizationDenial::new(
                AuthorizationGate::RepositoryScopeChain,
                format!("diagnostic repository {repository_id} is not enrolled"),
            )
        })?;
    let caller_root = project_root.unwrap_or(&target.root);
    let caller = registry.binding_for_root(caller_root).ok_or_else(|| {
        AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            format!("diagnostic root {caller_root} is not enrolled"),
        )
    })?;
    let request = AuthorizationRequest {
        caller_root,
        caller_repository_id: repository_id,
        caller_scope_id: &caller.scope_id,
        caller_scope_descriptor: caller.scope_descriptor.as_ref(),
        target_repository: repository_id,
        task_grant_level,
        action,
    };
    if project_root.is_some() {
        authorize_diagnostic(&request, caller_root)
    } else {
        authorize(&request)
    }
}

/// One repository admitted to a workspace-scoped Pull request.  The root and
/// scope identity come only from the installation registry after the ordinary
/// six-gate authorization pass; callers never supply either value as authority.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WorkspaceTargetV1 {
    pub repository_id: String,
    pub root: String,
    pub scope_id: String,
    #[serde(skip_serializing)]
    pub cortex_scope_descriptor: Value,
}

fn workspace_target_from_binding(binding: &RepositoryBindingV1) -> WorkspaceTargetV1 {
    WorkspaceTargetV1 {
        repository_id: binding.repository_id.clone(),
        root: binding.root.clone(),
        scope_id: binding.scope_id.clone(),
        cortex_scope_descriptor: binding_descriptor(binding),
    }
}

/// Resolve the repositories that a workspace Pull may read.  An empty
/// `requested_repository_ids` means the enrolled caller plus every explicitly
/// granted child.  A non-empty list is a caller-selected subset, but every row
/// still runs through the same read-only fan-out authorization gate as a direct
/// request.  Results are canonicalized by repository id so budget allocation
/// and receipts are deterministic.
pub fn authorized_workspace_targets(
    caller_root: &str,
    caller_repository_id: &str,
    caller_scope_id: &str,
    caller_scope_descriptor: Option<&Value>,
    requested_repository_ids: &[String],
) -> Result<Vec<WorkspaceTargetV1>, AuthorizationDenial> {
    const MAX_WORKSPACE_TARGETS: usize = 32;

    let registry = load_installation_registry()?;
    let caller_binding = registry.binding_for_root(caller_root).ok_or_else(|| {
        AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            format!("caller root {caller_root} is not enrolled in the installation registry"),
        )
    })?;
    if caller_binding.repository_id != caller_repository_id
        || caller_binding.scope_id != caller_scope_id
    {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::CallerTargetBinding,
            "workspace caller identity does not match the installation registry",
        ));
    }

    let mut ids = if requested_repository_ids.is_empty() {
        let mut ids = Vec::with_capacity(caller_binding.child_repository_ids.len() + 1);
        ids.push(caller_binding.repository_id.clone());
        ids.extend(caller_binding.child_repository_ids.iter().cloned());
        ids
    } else {
        requested_repository_ids
            .iter()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            "workspace request resolved no repository targets",
        ));
    }
    if ids.len() > MAX_WORKSPACE_TARGETS {
        return Err(AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            format!(
                "workspace target count {} exceeds {MAX_WORKSPACE_TARGETS}",
                ids.len()
            ),
        ));
    }

    let mut targets = Vec::with_capacity(ids.len());
    for repository_id in ids {
        authorize(&AuthorizationRequest {
            caller_root,
            caller_repository_id,
            caller_scope_id,
            caller_scope_descriptor,
            target_repository: &repository_id,
            task_grant_level: Some("read-only"),
            action: "context",
        })?;
        let binding = registry
            .binding_for_repository(&repository_id)
            .ok_or_else(|| {
                AuthorizationDenial::new(
                    AuthorizationGate::RepositoryScopeChain,
                    format!("workspace target {repository_id} disappeared from the registry"),
                )
            })?;
        targets.push(workspace_target_from_binding(binding));
    }
    Ok(targets)
}

/// The workspace aggregate must exercise exactly the same per-target
/// authorization primitive as a direct repository call (MBR-003). Returns the
/// effective level when the caller may reach the target for `action`; `None`
/// on any denial — the fan-out renders that target as a typed omission row,
/// it never silently widens scope.
///
/// Explicit fan-out task-authority contract: this primitive mirrors
/// `mcp/authorization.mjs canReachTarget` → `authorizeTarget` (line 52's
/// `taskGrantLevel || "read-only"`), NOT the direct-path caller-level fallback
/// of `mcp/server.mjs effectiveAuthorityFor`. The clamp is applied explicitly
/// below because this helper funnels through [`authorize`], whose absent-grant
/// default is the caller's own level. A mutating action therefore returns
/// `None` unconditionally here (fail closed); a caller carrying a real
/// task/session grant must call [`authorize`] directly.
pub fn can_reach_target(
    caller_root: &str,
    caller_repository_id: &str,
    caller_scope_id: &str,
    target_repository: &str,
    action: &str,
) -> Option<AuthorityLevel> {
    authorize(&AuthorizationRequest {
        caller_root,
        caller_repository_id,
        caller_scope_id,
        caller_scope_descriptor: None,
        target_repository,
        // FAN-OUT task clamp:
        // `taskGrantLevel || "read-only"`): applied explicitly because the
        // direct path this funnels through now falls back to caller_level on
        // an absent grant. The read-only slot cannot widen: it can only clamp
        // the intersection, so mutations fail closed (None) on this path.
        task_grant_level: Some("read-only"),
        action,
    })
    .ok()
    .map(|decision| decision.effective_level)
}

/// Port of mcp/repository-catalog.mjs `hasExplicitChildGrant` + the live
/// catalog agreement: the caller's persisted `child_repository_ids` grant must
/// name the target and the target must actually be a filesystem child of the
/// caller's workspace root, re-derived from disk on every check. Fails closed
/// whenever the caller carries no explicit grant or the containment cannot be
/// proven.
fn has_explicit_child_grant(caller: &RepositoryBindingV1, target: &RepositoryBindingV1) -> bool {
    if !caller
        .child_repository_ids
        .iter()
        .any(|granted| granted == &target.repository_id)
    {
        return false;
    }
    let caller_root = Path::new(&caller.root);
    let target_root = Path::new(&target.root);
    match (caller_root.canonicalize(), target_root.canonicalize()) {
        (Ok(caller_root), Ok(target_root)) => target_root.starts_with(&caller_root),
        _ => false,
    }
}

/// The installation binding the JS surface resolves for a caller root
/// (`mcp/installation-binding.mjs` semantics): the workspace runtime manifest
/// must exist above the root, name the membrane-local service, bind loopback,
/// and carry a valid port. Used by the native path to bind the installation
/// identity the grant chain trusts.
pub fn installation_binding_root_for(caller_root: &str) -> Result<PathBuf, AuthorizationDenial> {
    let mut current = PathBuf::from(caller_root);
    loop {
        if current.join(RUNTIME_MANIFEST_RELATIVE).is_file() {
            return Ok(current);
        }
        if !current.pop() {
            break;
        }
    }
    Err(AuthorizationDenial::new(
        AuthorizationGate::InstallationGrant,
        format!(
            "installation binding unavailable: {RUNTIME_MANIFEST_RELATIVE} not found above {caller_root}"
        ),
    ))
}

/// Validate the workspace runtime manifest found at a binding root
/// (`mcp/installation-binding.mjs readRuntime`): valid loopback port,
/// expected serviceId, loopback host.
pub fn validate_installation_manifest(binding_root: &Path) -> Result<(), AuthorizationDenial> {
    let manifest_path = binding_root.join(RUNTIME_MANIFEST_RELATIVE);
    let raw = std::fs::read(&manifest_path).map_err(|error| {
        AuthorizationDenial::new(
            AuthorizationGate::InstallationGrant,
            format!(
                "installation binding unavailable {}: {error}",
                manifest_path.display()
            ),
        )
    })?;
    let manifest: Value = serde_json::from_slice(&raw).map_err(|error| {
        AuthorizationDenial::new(
            AuthorizationGate::InstallationGrant,
            format!(
                "installation binding unavailable {}: {error}",
                manifest_path.display()
            ),
        )
    })?;
    let deny = |detail: String| {
        AuthorizationDenial::new(
            AuthorizationGate::InstallationGrant,
            format!("installation binding unavailable: {detail}"),
        )
    };
    let port = manifest
        .get("port")
        .and_then(Value::as_u64)
        .ok_or_else(|| deny("runtime port is invalid".into()))?;
    if !(1024..=65535).contains(&port) {
        return Err(deny("runtime port is invalid".into()));
    }
    if manifest.get("serviceId").and_then(Value::as_str) != Some(RUNTIME_SERVICE_ID) {
        return Err(deny("runtime serviceId mismatch".into()));
    }
    if let Some(host) = manifest.get("host").and_then(Value::as_str) {
        if !host.is_empty() && host != "127.0.0.1" {
            return Err(deny("runtime host must be loopback".into()));
        }
    }
    Ok(())
}

/// Host environment suffix that turns caller-scoped memory off.
pub const MEMORY_SCOPE_SWITCH: &str = "MEMORY_SCOPE";

pub fn memory_scope_enforced() -> bool {
    !crate::paths::host_env(MEMORY_SCOPE_SWITCH)
        .ok()
        .is_some_and(|value| matches!(value.trim(), "off" | "0" | "false"))
}

/// Host environment suffix that names the calling principal.
pub const MEMORY_CALLER: &str = "CALLER";

struct NamedMemoryCaller {
    subject_id: String,
    household_id: Option<String>,
    agent_id: String,
}

fn named_memory_caller(name: &str) -> Result<NamedMemoryCaller, AuthorizationDenial> {
    let token = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let named = match name.split_once(':') {
        Some(("specialist", id)) if token(id) => Some(NamedMemoryCaller {
            subject_id: format!("specialist-{id}"),
            household_id: None,
            agent_id: id.to_owned(),
        }),
        Some(("guest", id)) if token(id) => Some(NamedMemoryCaller {
            subject_id: format!("guest-{id}"),
            household_id: None,
            agent_id: session_agent_id(),
        }),
        Some(("member", person)) => person
            .split_once('@')
            .filter(|(id, household)| token(id) && token(household))
            .map(|(id, household)| NamedMemoryCaller {
                subject_id: format!("person-{id}"),
                household_id: Some(format!("household-{household}")),
                agent_id: session_agent_id(),
            }),
        _ => None,
    };
    named.ok_or_else(|| {
        AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            "memory caller is not specialist:<id>, guest:<id> or member:<id>@<household>",
        )
    })
}

pub fn session_named_caller() -> Result<Option<String>, AuthorizationDenial> {
    let Some(name) = std::env::var_os(crate::paths::host_env_name(MEMORY_CALLER)) else {
        return Ok(None);
    };
    let name = name.to_string_lossy().into_owned();
    named_memory_caller(&name)?;
    Ok(Some(name))
}

#[derive(Debug, Clone)]
pub struct AuthenticatedMemoryCaller<'a> {
    pub caller_root: &'a str,
    pub subject_id: &'a str,
    pub household_id: Option<&'a str>,
    pub agent_id: &'a str,
    pub purpose: &'a str,
    pub cleared_domains: &'a [String],
    pub owner: bool,
}

pub fn mint_caller_scope(
    caller: &AuthenticatedMemoryCaller<'_>,
) -> Result<CallerScopeV1, AuthorizationDenial> {
    let scope_descriptor = match authorize_context_read(caller.caller_root)? {
        ContextReadScope::Enrolled {
            scope_descriptor, ..
        } => serde_json::from_value::<ScopeDescriptorV1>(scope_descriptor).ok(),
        ContextReadScope::Unenrolled => None,
    };
    CallerScopeV1::mint(
        caller.subject_id,
        caller.household_id.map(str::to_owned),
        caller.agent_id,
        scope_descriptor,
        caller.purpose,
        caller.cleared_domains.to_vec(),
    )
    .map(|scope| {
        if caller.owner {
            scope.as_owner()
        } else {
            scope
        }
    })
    .map_err(|error| {
        AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            format!("memory caller scope refused: {error}"),
        )
    })
}

pub const OWNER_SUBJECT_ID: &str = "owner";
pub const SESSION_PURPOSE: &str = "general";
const SESSION_AGENT_FALLBACK: &str = "cli";

fn session_agent_id() -> String {
    crate::paths::host_env("CLIENT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .unwrap_or_else(|| SESSION_AGENT_FALLBACK.to_owned())
}

pub fn session_caller_root() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn session_memory_caller() -> Result<Option<CallerScopeV1>, AuthorizationDenial> {
    session_memory_caller_for(false, None, None)
}

pub fn session_memory_caller_for(
    enforce_requested: bool,
    caller_name: Option<&str>,
    caller_root: Option<&str>,
) -> Result<Option<CallerScopeV1>, AuthorizationDenial> {
    let named = match session_named_caller()?.as_deref().or(caller_name) {
        Some(name) => Some(named_memory_caller(name)?),
        None => None,
    };
    if named.is_none() && !(enforce_requested || memory_scope_enforced()) {
        return Ok(None);
    }
    let caller_root = match caller_root.map(str::trim).filter(|root| !root.is_empty()) {
        Some(root) => root.to_owned(),
        None => session_caller_root(),
    };
    let owner = named.is_none();
    let caller = named.unwrap_or_else(|| NamedMemoryCaller {
        subject_id: OWNER_SUBJECT_ID.to_owned(),
        household_id: None,
        agent_id: session_agent_id(),
    });
    let cleared_domains: Vec<String> = Vec::new();
    mint_caller_scope(&AuthenticatedMemoryCaller {
        caller_root: &caller_root,
        subject_id: &caller.subject_id,
        household_id: caller.household_id.as_deref(),
        agent_id: &caller.agent_id,
        purpose: SESSION_PURPOSE,
        cleared_domains: &cleared_domains,
        owner,
    })
    .map(Some)
}

pub fn memory_visibility(
    caller: Option<&CallerScopeV1>,
    first_index: usize,
) -> Result<Option<VisibilityFilter>, AuthorizationDenial> {
    if !memory_scope_enforced() {
        return Ok(None);
    }
    match caller {
        Some(caller) => Ok(Some(caller.visibility_filter(first_index))),
        None => Err(AuthorizationDenial::new(
            AuthorizationGate::RepositoryScopeChain,
            "memory query refused: no authenticated caller scope",
        )),
    }
}
