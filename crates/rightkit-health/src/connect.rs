//! The connector seam (Prana DOM-4): how a clinical source (a FHIR server reached through SMART on FHIR)
//! is linked to one person, kept read-only, synced under that person's authority, and disconnected.
//!
//! Nothing here opens a socket, reads the environment, reads a clock or stores a value. The host does the
//! network, the vault and the storage behind the traits in this module and in `crate::feed`.
//!
//! Secrets (C50, C60). A [`Link`] holds [`VaultRef`] references, never a secret. A secret is read from the
//! [`Vault`] at the moment of a call, handed to a closure as a [`Secret`] that cannot be cloned, serialised or
//! printed, and zeroed when it drops. Any hosted component that holds a secret is declared in the
//! [`HostedDeclaration`] given at link time, with what it can see, and [`Link::hosted_note`] returns the lines
//! for the hand-back note.
//!
//! Read only. [`read_only_scopes`] accepts only patient-launch, read or search SMART scopes for resources this
//! crate has a record type for; any write, wildcard, user or system scope, and the `Patient` resource itself
//! (which carries a name), is refused at link time.
//!
//! One person. A [`Link`] is bound at link time to the namespace and subject of the human context that made it
//! and to the [`PatientRef`] that person recorded. A later context for any other subject gets
//! [`ConnectError::NotFound`], the same answer as a link that does not exist.

use crate::access::{AuthContext, Caller, Denial, Destination, Exposure};
use crate::erase::{EraseTarget, PurgeFailed};
use crate::feed::PatientRef;
use crate::meta::Scope;
use crate::text::{
    redacted_debug, ActorId, AgentId, Namespace, PersonId, ProviderId, Purpose, SourceId, Text,
    VaultRef,
};
use rightkit_profile::{Area, Switches};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Why a connector operation was refused or failed. No variant carries a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectError {
    /// Every authorisation failure, a subject that is not the link's, and a link that does not exist.
    NotFound,
    /// A token or declaration is malformed.
    BadValue,
    /// A product or scope that is not read-only, or that this crate has no record type for.
    ProductRefused,
    /// A link needs at least one scope and one credential reference.
    NothingToLink,
    /// The link is revoked.
    LinkInactive,
    /// The batch was fetched from a cursor that is not the held one; fetch again from the held cursor.
    StaleCursor,
    /// A record or removal does not belong to this link's namespace, person, source, scope or patient.
    Mismatch,
    /// A webhook delivery failed verification for any reason.
    BadSignature,
    /// The vault could not give the secret.
    VaultUnavailable,
    /// The host's store did not commit; nothing advanced.
    CommitFailed,
    /// A batch or delivery is larger than this crate reads.
    TooLarge,
    /// A revision counter does not fit.
    Overflow,
    /// The purge of synced data did not complete.
    PurgeFailed,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ConnectError::NotFound => "not found",
            ConnectError::BadValue => "malformed token or declaration",
            ConnectError::ProductRefused => "only read products are allowed",
            ConnectError::NothingToLink => "a link needs a scope and a credential",
            ConnectError::LinkInactive => "link is revoked",
            ConnectError::StaleCursor => "batch does not continue from the held cursor",
            ConnectError::Mismatch => "record does not belong to this link",
            ConnectError::BadSignature => "delivery failed verification",
            ConnectError::VaultUnavailable => "vault unavailable",
            ConnectError::CommitFailed => "store did not commit",
            ConnectError::TooLarge => "batch is too large",
            ConnectError::Overflow => "revision does not fit",
            ConnectError::PurgeFailed => "purge did not complete",
        })
    }
}

impl std::error::Error for ConnectError {}

impl From<Denial> for ConnectError {
    fn from(_: Denial) -> ConnectError {
        ConnectError::NotFound
    }
}

macro_rules! opaque_token {
    ($(#[$meta:meta])* $name:ident, $max:expr) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ConnectError> {
                let value = value.into();
                if !value.is_empty()
                    && value.len() <= $max
                    && value.bytes().all(|b| b.is_ascii_graphic())
                {
                    Ok(Self(value))
                } else {
                    Err(ConnectError::BadValue)
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = ConnectError;
            fn try_from(value: String) -> Result<Self, ConnectError> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }

        redacted_debug!($name);
    };
}

opaque_token!(
    /// An identifier the source assigns (a FHIR resource id, a patient id, an issuer). Visible ASCII, 1 to
    /// 256 bytes. It is kept as the source wrote it; it is never parsed and never printed.
    ExternalId,
    256
);
opaque_token!(
    /// A sync cursor the source returned. Visible ASCII, 1 to 1024 bytes. Opaque; never printed.
    Cursor,
    1024
);

/// The kinds of secret a link may hold in the vault. SMART access and refresh tokens are
/// [`SecretKind::AccessToken`] and [`SecretKind::RefreshToken`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    AccessToken,
    RefreshToken,
    ClientSecret,
    WebhookSigningSecret,
}

impl SecretKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SecretKind::AccessToken => "access token",
            SecretKind::RefreshToken => "refresh token",
            SecretKind::ClientSecret => "client secret",
            SecretKind::WebhookSigningSecret => "webhook signing secret",
        }
    }
}

/// A secret read from the vault for one call. It has no `Clone`, no `Serialize` and no `Debug` over its
/// bytes, and it overwrites them with zeros when it drops.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Secret {
        Secret(bytes)
    }

    /// The bytes, for the one provider call or signature check the closure makes.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

redacted_debug!(Secret);

/// The vault could not read or destroy a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultUnavailable;

/// The vault, implemented by the host (VLT-2). Secrets live only here: not in an environment variable, an
/// agent file, a log, a journey record or a prompt.
pub trait Vault {
    /// Read a secret at the moment of the call. The host scopes and shortens its life where the provider
    /// supports it (C50).
    fn read(&self, reference: &VaultRef) -> Result<Secret, VaultUnavailable>;
    /// Destroy the secret locally.
    fn destroy(&self, reference: &VaultRef) -> Result<(), VaultUnavailable>;
}

/// A vault reference and the kind of secret it names.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    pub reference: VaultRef,
    pub kind: SecretKind,
}

redacted_debug!(Credential);

/// What a hosted component can see.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostedSees {
    Nothing,
    /// That a link exists and when it synced; no record value.
    ConnectionMetadata,
    /// Record values of these scopes.
    Values(Vec<Scope>),
}

/// A hosted component that holds a secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedComponent {
    pub name: Text,
    /// The secrets it holds; never empty.
    pub holds: Vec<SecretKind>,
    pub sees: HostedSees,
}

redacted_debug!(HostedComponent);

/// The explicit statement a link request makes about hosting (C60). There is no default: a request says
/// either that no hosted component holds a secret or names each one.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostedDeclaration {
    NoneHeld,
    Declared(Vec<HostedComponent>),
}

redacted_debug!(HostedDeclaration);

fn hosted_lines(components: &[HostedComponent]) -> Vec<String> {
    if components.is_empty() {
        return vec!["no hosted component holds a secret".to_owned()];
    }
    components
        .iter()
        .map(|component| {
            let holds: Vec<&str> = component.holds.iter().map(|kind| kind.as_str()).collect();
            let sees = match &component.sees {
                HostedSees::Nothing => "nothing".to_owned(),
                HostedSees::ConnectionMetadata => "connection metadata".to_owned(),
                HostedSees::Values(scopes) => format!("values of {scopes:?}"),
            };
            format!(
                "{} holds {}; it can see {}",
                component.name.as_str(),
                holds.join(", "),
                sees
            )
        })
        .collect()
}

fn validate_hosted(
    declaration: HostedDeclaration,
    linked: &[Scope],
) -> Result<Vec<HostedComponent>, ConnectError> {
    let components = match declaration {
        HostedDeclaration::NoneHeld => return Ok(Vec::new()),
        HostedDeclaration::Declared(components) if components.is_empty() => {
            return Err(ConnectError::BadValue)
        }
        HostedDeclaration::Declared(components) => components,
    };
    for component in &components {
        let sees_ok = match &component.sees {
            HostedSees::Values(scopes) => {
                !scopes.is_empty() && scopes.iter().all(|scope| linked.contains(scope))
            }
            HostedSees::Nothing | HostedSees::ConnectionMetadata => true,
        };
        if component.holds.is_empty() || !sees_ok {
            return Err(ConnectError::BadValue);
        }
    }
    Ok(components)
}

/// The scopes a requested list of SMART scopes would read, or a refusal. Only `patient/<Resource>.read` and
/// the v2 forms made of `r` and `s` are accepted, for AllergyIntolerance, Condition, MedicationRequest,
/// MedicationStatement, Observation, DiagnosticReport and Encounter, plus the launch and identity scopes
/// `launch/patient`, `openid`, `fhirUser`, `offline_access` and `online_access`. Everything else, including
/// any write, a wildcard, a `user/` or `system/` scope and `Patient`, is [`ConnectError::ProductRefused`].
pub fn read_only_scopes(requested: &[String]) -> Result<Vec<Scope>, ConnectError> {
    let mut scopes: Vec<Scope> = Vec::new();
    for raw in requested {
        let raw = raw.as_str();
        if matches!(
            raw,
            "launch/patient" | "openid" | "fhirUser" | "offline_access" | "online_access"
        ) {
            continue;
        }
        let Some(rest) = raw.strip_prefix("patient/") else {
            return Err(ConnectError::ProductRefused);
        };
        let Some((resource, permission)) = rest.split_once('.') else {
            return Err(ConnectError::ProductRefused);
        };
        let permission = permission
            .split_once('?')
            .map_or(permission, |(head, _)| head);
        let read_only = permission == "read"
            || (!permission.is_empty() && permission.bytes().all(|b| matches!(b, b'r' | b's')));
        if !read_only {
            return Err(ConnectError::ProductRefused);
        }
        let mapped: &[Scope] = match resource {
            "AllergyIntolerance" => &[Scope::Allergies],
            "Condition" => &[Scope::Conditions],
            "MedicationRequest" | "MedicationStatement" => &[Scope::Medications],
            "Observation" => &[Scope::Observations, Scope::LabResults],
            "DiagnosticReport" => &[Scope::LabResults],
            "Encounter" => &[Scope::Visits],
            _ => return Err(ConnectError::ProductRefused),
        };
        for scope in mapped {
            if !scopes.contains(scope) {
                scopes.push(*scope);
            }
        }
    }
    if scopes.is_empty() {
        Err(ConnectError::NothingToLink)
    } else {
        Ok(scopes)
    }
}

/// The connector operations. Connect, disconnect and purge are human-only; a sync is internal (host code
/// acting for a link a human made). None is a model tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAction {
    Connect,
    Sync,
    Disconnect,
    PurgeSynced,
}

impl ConnectAction {
    pub const ALL: [ConnectAction; 4] = [
        ConnectAction::Connect,
        ConnectAction::Sync,
        ConnectAction::Disconnect,
        ConnectAction::PurgeSynced,
    ];

    pub fn exposure(self) -> Exposure {
        match self {
            ConnectAction::Connect | ConnectAction::Disconnect | ConnectAction::PurgeSynced => {
                Exposure::HumanOnly
            }
            ConnectAction::Sync => Exposure::Internal,
        }
    }

    /// The connector operations a model may be given as tools. Always empty: a Class A scan can assert it.
    pub fn model_tools() -> Vec<ConnectAction> {
        ConnectAction::ALL
            .into_iter()
            .filter(|action| action.exposure() == Exposure::ModelTool)
            .collect()
    }

    /// Disconnect and purge withdraw access and remove data. They stay available to the person on their own
    /// surface whatever the grants, consent and switch now say, so a person is never stranded with a link or
    /// synced data they cannot remove.
    fn is_withdrawal(self) -> bool {
        matches!(self, ConnectAction::Disconnect | ConnectAction::PurgeSynced)
    }
}

/// Decide a connector operation at the context level. Deny wins. `scopes` are the scopes the link covers.
pub fn authorise_connect(
    ctx: &AuthContext,
    action: ConnectAction,
    scopes: &[Scope],
    switches: Switches,
    now_ms: i64,
) -> Result<(), Denial> {
    if now_ms >= ctx.expires_at_ms {
        return Err(Denial::Expired);
    }
    let reachable = match action.exposure() {
        Exposure::HumanOnly => ctx.caller == Caller::Human,
        Exposure::ModelTool => true,
        Exposure::Internal => ctx.caller != Caller::Model,
    };
    if !reachable || ctx.destination == Destination::ModelRoute {
        return Err(Denial::VerbNotExposed);
    }
    if action.is_withdrawal() {
        return Ok(());
    }
    if !ctx.consent_active {
        return Err(Denial::ConsentInactive);
    }
    if scopes.is_empty() {
        return Err(Denial::ScopeNotGranted);
    }
    if scopes.iter().any(|scope| ctx.denied.contains(scope)) {
        return Err(Denial::ScopeDenied);
    }
    if scopes.iter().any(|scope| !ctx.scopes.contains(scope)) {
        return Err(Denial::ScopeNotGranted);
    }
    if !switches.allows(Area::Health.floor()) {
        return Err(Denial::SwitchOff);
    }
    Ok(())
}

/// Whether a link may sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Active,
    Revoked,
}

/// The cursor held for one scope.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeCursor {
    pub scope: Scope,
    pub cursor: Cursor,
}

/// What a person asks to link. `requested` holds the SMART scopes the source would be asked for; the vault
/// references name secrets the host already stored; `patient` is the explicit subject linkage the person
/// recorded.
pub struct LinkRequest {
    pub source: SourceId,
    pub provider: ProviderId,
    pub requested: Vec<String>,
    pub patient: PatientRef,
    pub credentials: Vec<Credential>,
    pub hosted: HostedDeclaration,
}

redacted_debug!(LinkRequest);

/// A source linked to one namespace and one subject person. Serialise it for the partition; it holds ids,
/// scopes, vault references and cursors, never a secret or a record value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub(crate) namespace: Namespace,
    pub(crate) person: PersonId,
    pub(crate) source: SourceId,
    pub(crate) provider: ProviderId,
    pub(crate) patient: PatientRef,
    pub(crate) scopes: Vec<Scope>,
    pub(crate) credentials: Vec<Credential>,
    pub(crate) hosted: Vec<HostedComponent>,
    pub(crate) cursors: Vec<ScopeCursor>,
    pub(crate) sync_revision: u64,
    pub(crate) state: LinkState,
    pub(crate) provider_revoke_pending: bool,
}

redacted_debug!(Link);

impl Link {
    /// Link a source for the context's own subject. Human-only. Refuses any request for more than read
    /// access, a scope the context was not granted, and a link with no credential reference.
    pub fn connect(
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        request: LinkRequest,
    ) -> Result<Link, ConnectError> {
        let scopes = read_only_scopes(&request.requested)?;
        authorise_connect(ctx, ConnectAction::Connect, &scopes, switches, now_ms)?;
        if request.credentials.is_empty() {
            return Err(ConnectError::NothingToLink);
        }
        let hosted = validate_hosted(request.hosted, &scopes)?;
        Ok(Link {
            namespace: ctx.namespace.clone(),
            person: ctx.subject.clone(),
            source: request.source,
            provider: request.provider,
            patient: request.patient,
            scopes,
            credentials: request.credentials,
            hosted,
            cursors: Vec::new(),
            sync_revision: 0,
            state: LinkState::Active,
            provider_revoke_pending: false,
        })
    }

    pub fn namespace(&self) -> &Namespace {
        &self.namespace
    }

    pub fn person(&self) -> &PersonId {
        &self.person
    }

    pub fn source(&self) -> &SourceId {
        &self.source
    }

    pub fn provider(&self) -> &ProviderId {
        &self.provider
    }

    pub fn patient(&self) -> &PatientRef {
        &self.patient
    }

    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    pub fn state(&self) -> LinkState {
        self.state
    }

    pub fn sync_revision(&self) -> u64 {
        self.sync_revision
    }

    /// Whether a provider-side revoke is still owed after a disconnect.
    pub fn provider_revoke_pending(&self) -> bool {
        self.provider_revoke_pending
    }

    /// The cursor held for `scope`.
    pub fn cursor(&self, scope: Scope) -> Option<&Cursor> {
        self.cursors
            .iter()
            .find(|held| held.scope == scope)
            .map(|held| &held.cursor)
    }

    pub(crate) fn set_cursor(&mut self, scope: Scope, cursor: Cursor) {
        match self.cursors.iter_mut().find(|held| held.scope == scope) {
            Some(held) => held.cursor = cursor,
            None => self.cursors.push(ScopeCursor { scope, cursor }),
        }
    }

    /// The lines for the hand-back note: each hosted component, the secrets it holds and what it can see.
    pub fn hosted_note(&self) -> Vec<String> {
        hosted_lines(&self.hosted)
    }

    /// Decide `action` for `ctx` on this link. A context for another namespace or subject gets
    /// [`ConnectError::NotFound`]; a revoked link cannot sync.
    pub fn authorise(
        &self,
        ctx: &AuthContext,
        action: ConnectAction,
        switches: Switches,
        now_ms: i64,
    ) -> Result<(), ConnectError> {
        if ctx.namespace != self.namespace || ctx.subject != self.person {
            return Err(ConnectError::NotFound);
        }
        authorise_connect(ctx, action, &self.scopes, switches, now_ms)?;
        if self.state == LinkState::Revoked && action == ConnectAction::Sync {
            return Err(ConnectError::LinkInactive);
        }
        Ok(())
    }

    pub(crate) fn with_secret_unchecked<V: Vault, T>(
        &self,
        vault: &V,
        kind: SecretKind,
        run: impl FnOnce(&Secret) -> T,
    ) -> Result<T, ConnectError> {
        let credential = self
            .credentials
            .iter()
            .find(|credential| credential.kind == kind)
            .ok_or(ConnectError::NothingToLink)?;
        let secret = vault
            .read(&credential.reference)
            .map_err(|_| ConnectError::VaultUnavailable)?;
        Ok(run(&secret))
    }

    /// Read the secret of `kind` from the vault now, run `run` with it (the provider call is made there), and
    /// drop it. The secret is not kept anywhere else. Authorised as a sync.
    pub fn with_secret<V: Vault, T>(
        &self,
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        vault: &V,
        kind: SecretKind,
        run: impl FnOnce(&Secret) -> T,
    ) -> Result<T, ConnectError> {
        self.authorise(ctx, ConnectAction::Sync, switches, now_ms)?;
        self.with_secret_unchecked(vault, kind, run)
    }
}

/// The provider's own revoke did not complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevokeFailed;

/// What a [`ProviderRevoke`] may do: read a secret of the link being disconnected.
pub struct RevokeAccess<'a, V: Vault> {
    link: &'a Link,
    vault: &'a V,
}

impl<V: Vault> RevokeAccess<'_, V> {
    /// Read the secret of `kind` for the revoke call and drop it afterwards.
    pub fn with_secret<T>(
        &self,
        kind: SecretKind,
        run: impl FnOnce(&Secret) -> T,
    ) -> Result<T, ConnectError> {
        self.link.with_secret_unchecked(self.vault, kind, run)
    }
}

/// Revokes the grant at the provider, implemented by the host.
pub trait ProviderRevoke {
    fn revoke_at_provider<V: Vault>(
        &self,
        access: &RevokeAccess<'_, V>,
    ) -> Result<(), RevokeFailed>;
}

/// How one disconnect step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    Done,
    Failed,
}

/// What the Membrane's purge is asked to remove for a whole source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourcePurgePlan {
    pub namespace: Namespace,
    pub person: PersonId,
    /// Every record of this source goes, every revision.
    pub source: SourceId,
    pub scopes: Vec<Scope>,
    pub targets: Vec<EraseTarget>,
}

/// The proof a source purge left: ids and a time, never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceTombstone {
    pub namespace: Namespace,
    pub person: PersonId,
    pub source: SourceId,
    pub scopes: Vec<Scope>,
    pub erased_at_ms: i64,
}

/// The Membrane's purge of one source's synced data, implemented by the host.
pub trait PurgeSource {
    fn purge_source(&self, plan: &SourcePurgePlan) -> Result<(), PurgeFailed>;
}

/// The offer to purge what a link synced, made when it is disconnected. Nothing is purged until the person
/// accepts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeOffer {
    pub namespace: Namespace,
    pub person: PersonId,
    pub source: SourceId,
    pub scopes: Vec<Scope>,
}

impl PurgeOffer {
    /// The person accepts: purge every synced record of the source, with a tombstone. Human-only, and only
    /// for the offer's own subject.
    pub fn accept<P: PurgeSource>(
        &self,
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        purge: &P,
    ) -> Result<SourceTombstone, ConnectError> {
        if ctx.namespace != self.namespace || ctx.subject != self.person {
            return Err(ConnectError::NotFound);
        }
        authorise_connect(
            ctx,
            ConnectAction::PurgeSynced,
            &self.scopes,
            switches,
            now_ms,
        )?;
        let plan = SourcePurgePlan {
            namespace: self.namespace.clone(),
            person: self.person.clone(),
            source: self.source.clone(),
            scopes: self.scopes.clone(),
            targets: EraseTarget::ALL.to_vec(),
        };
        purge
            .purge_source(&plan)
            .map_err(|_| ConnectError::PurgeFailed)?;
        Ok(SourceTombstone {
            namespace: plan.namespace,
            person: plan.person,
            source: plan.source,
            scopes: plan.scopes,
            erased_at_ms: now_ms,
        })
    }
}

/// What a disconnect did. The link is revoked whatever the steps say, so nothing syncs again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disconnected {
    /// The link, revoked. Store it in place of the old one.
    pub link: Link,
    /// Whether the local secrets were destroyed.
    pub local: StepOutcome,
    /// Whether the provider revoked the grant. `Failed` leaves [`Link::provider_revoke_pending`] set and the
    /// screen must tell the person to revoke at the provider.
    pub provider: StepOutcome,
    /// The offer to purge synced data.
    pub purge_offer: PurgeOffer,
}

impl Link {
    /// Disconnect: revoke at the provider, destroy the secrets locally, mark the link revoked, and offer to
    /// purge the synced data. Human-only. The local steps run even when the provider's revoke fails.
    pub fn disconnect<V: Vault, P: ProviderRevoke>(
        &self,
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        vault: &V,
        provider: &P,
    ) -> Result<Disconnected, ConnectError> {
        self.authorise(ctx, ConnectAction::Disconnect, switches, now_ms)?;
        let provider_outcome =
            match provider.revoke_at_provider(&RevokeAccess { link: self, vault }) {
                Ok(()) => StepOutcome::Done,
                Err(RevokeFailed) => StepOutcome::Failed,
            };
        let mut local = StepOutcome::Done;
        for credential in &self.credentials {
            if vault.destroy(&credential.reference).is_err() {
                local = StepOutcome::Failed;
            }
        }
        let mut link = self.clone();
        link.state = LinkState::Revoked;
        link.provider_revoke_pending = provider_outcome == StepOutcome::Failed;
        if local == StepOutcome::Done {
            link.credentials.clear();
        }
        let purge_offer = PurgeOffer {
            namespace: self.namespace.clone(),
            person: self.person.clone(),
            source: self.source.clone(),
            scopes: self.scopes.clone(),
        };
        Ok(Disconnected {
            link,
            local,
            provider: provider_outcome,
            purge_offer,
        })
    }
}

/// How a connector operation ended, for the audit row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectOutcome {
    Allowed,
    /// Refused at the context level; the host-side reason. The caller saw only `NotFound`.
    Refused(Denial),
    Failed(ConnectError),
}

/// One content-free audit row for a connector operation: ids, an action, counts and a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAuditRow {
    pub actor: ActorId,
    pub agent: Option<AgentId>,
    pub caller: Caller,
    pub namespace: Namespace,
    pub subject: PersonId,
    pub source: SourceId,
    pub action: ConnectAction,
    pub purpose: Purpose,
    pub destination: Destination,
    pub outcome: ConnectOutcome,
    /// Records inserted, replaced and removed together; zero for anything else.
    pub changed: u32,
    pub consent_revision: u64,
    pub grant_revision: u64,
    pub at_ms: i64,
}

impl ConnectAuditRow {
    /// The row for `result`. The outcome is `Refused` with the reason when the context-level decision says
    /// no, otherwise `Allowed` or `Failed` as the result says.
    pub fn record<T>(
        ctx: &AuthContext,
        switches: Switches,
        now_ms: i64,
        action: ConnectAction,
        scopes: &[Scope],
        source: &SourceId,
        result: &Result<T, ConnectError>,
    ) -> ConnectAuditRow {
        let outcome = match authorise_connect(ctx, action, scopes, switches, now_ms) {
            Err(denial) => ConnectOutcome::Refused(denial),
            Ok(()) => match result {
                Ok(_) => ConnectOutcome::Allowed,
                Err(error) => ConnectOutcome::Failed(*error),
            },
        };
        ConnectAuditRow {
            actor: ctx.actor.clone(),
            agent: ctx.agent.clone(),
            caller: ctx.caller,
            namespace: ctx.namespace.clone(),
            subject: ctx.subject.clone(),
            source: source.clone(),
            action,
            purpose: ctx.purpose.clone(),
            destination: ctx.destination,
            outcome,
            changed: 0,
            consent_revision: ctx.consent_revision,
            grant_revision: ctx.grant_revision,
            at_ms: now_ms,
        }
    }

    /// Set the count of records inserted, replaced and removed. A refused row keeps zero.
    pub fn with_changed(mut self, changed: u32) -> ConnectAuditRow {
        if !matches!(self.outcome, ConnectOutcome::Refused(_)) {
            self.changed = changed;
        }
        self
    }

    /// Whether `viewer` may see this row: a person sees rows about themselves only.
    pub fn visible_to(&self, viewer: &PersonId) -> bool {
        self.subject == *viewer
    }
}
