//! Grants version 2 (P6.2) and the `vault.grant.*` methods (C6).
//!
//! A grant is one item and field, one kind of use (`call`, `proxy`, `token`, `run`, `fill`), one destination, an
//! end, an idle limit, a number of uses, the agent's stated reason and how the owner approved it. The owner approves
//! it once; the agent then uses it by id until it runs out, is revoked, the item's destination changes or the vault
//! locks. No method answers a stored secret: `proxy` answers a local address, `run` the output of the approved
//! command, `fill` nothing but the outcome, and `token` a short-lived token minted from the secret.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_password_vault::engine::{Caller, Channel, JobResult, VaultAccess, VaultHandle};
use rightkit_password_vault::policy::{ApprovalMode, Grant, Operation, PrincipalStatus};
use rightkit_password_vault::{SecretString, Vault};
use rightkit_vault_connectors::mint::{
    github_installation_token, revoke_github_token, GithubScope,
};
use rightkit_vault_connectors::pinned::Pinned;
use rightkit_vault_connectors::proxy::{
    safe_target, Asked as Sent, Credential, Gate, Proxy, Refused,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::*;
use crate::owner_check::Approval;

/// How long a grant lasts unless the owner says otherwise, and the most an agent may ask for.
pub(super) const DEFAULT_GRANT_SECONDS: u64 = 8 * 60 * 60;
/// The most the owner may give a grant when approving it.
pub(super) const MAX_GRANT_SECONDS: u64 = 30 * 24 * 60 * 60;
/// Denials and unexpected destinations after which an agent is suspended until it is paired again.
pub(super) const SUSPEND_AFTER: u32 = 5;
const RUN_TIMEOUT: Duration = Duration::from_secs(300);
/// Vault local record holding active minted GitHub token leases for restart reconciliation (ISS-16).
const TOKEN_LEASES_RECORD: &str = "agent-token-leases";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedLease {
    grant_id: String,
    token: String,
    expires_at: u64,
}
/// The request headers the proxy may put a credential in.
const CREDENTIAL_HEADERS: &[&str] = &[
    "authorization",
    "x-api-key",
    "api-key",
    "x-auth-token",
    "private-token",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(super) enum UseKind {
    #[default]
    Call,
    Proxy,
    Token,
    Run,
    Fill,
}

impl UseKind {
    pub(super) fn name(self) -> &'static str {
        match self {
            UseKind::Call => "call",
            UseKind::Proxy => "proxy",
            UseKind::Token => "token",
            UseKind::Run => "run",
            UseKind::Fill => "fill",
        }
    }

    fn parse(text: &str) -> Option<UseKind> {
        [
            UseKind::Call,
            UseKind::Proxy,
            UseKind::Token,
            UseKind::Run,
            UseKind::Fill,
        ]
        .into_iter()
        .find(|k| k.name() == text)
    }

    pub(super) fn tier(self) -> u8 {
        match self {
            UseKind::Token => 2,
            _ => 1,
        }
    }

    pub(super) fn default_uses(self) -> u64 {
        match self.tier() {
            2 => 50,
            _ => 200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub variable: String,
    /// Over the command and the files it names, taken when it was asked for.
    pub sha256: String,
}

impl CommandSpec {
    fn pinned(&self) -> Pinned {
        Pinned {
            program: PathBuf::from(&self.program),
            args: self.args.clone(),
            cwd: PathBuf::from(&self.cwd),
            variable: self.variable.clone(),
        }
    }

    pub(super) fn line(&self) -> String {
        std::iter::once(&self.program)
            .chain(&self.args)
            .map(|a| format!("{a:?}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What a grant covers beyond the policy's [`Grant`]. A grant stored before format 3 has the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Terms {
    pub kind: UseKind,
    pub field: String,
    #[serde(default)]
    pub command: Option<CommandSpec>,
    #[serde(default)]
    pub fill_target: Option<String>,
    #[serde(default)]
    pub auth_header: String,
    #[serde(default)]
    pub auth_prefix: String,
    #[serde(default)]
    pub permissions: BTreeMap<String, String>,
    #[serde(default)]
    pub repositories: Vec<String>,
    #[serde(default)]
    pub idle_seconds: Option<u64>,
    /// A pinned command's output goes back to the agent. Only the owner sets it, at approval: a command can turn the
    /// credential into something no filter knows.
    #[serde(default)]
    pub show_output: bool,
}

/// How the owner approved a grant.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct StoredApproval {
    pub method: String,
    pub at: u64,
    /// The six digits the prompt and the agent both showed.
    pub code: String,
    /// SHA-256 of the facts the owner was shown.
    pub statement: String,
    #[serde(default)]
    pub signature: Option<String>,
}

impl StoredApproval {
    pub(super) fn new(approval: Approval, at: u64, code: String, statement: String) -> Self {
        StoredApproval {
            method: approval.method,
            at,
            code,
            statement,
            signature: approval.signature,
        }
    }
}

/// The six digits that tie a prompt to the request the agent says it made.
pub(super) fn matching_code(request_id: &str, plan_hash: &str) -> String {
    let digest = sha_hex(&["code", request_id, plan_hash]);
    let n = digest
        .get(..8)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .unwrap_or(0);
    format!("{:06}", n % 1_000_000)
}

/// Where an item's credential is meant to go. A grant is void once this changes. Secrets are not part of it: a
/// rotated secret keeps its grants.
pub(super) fn destination_of(vault: &Vault, item_id: &str) -> Option<String> {
    let item = vault.get(item_id).ok()?;
    let mut parts: Vec<String> = vec![item.collection.clone()];
    parts.extend(item.origins.iter().map(|o| format!("origin {o}")));
    parts.extend(item.fields.iter().map(|(k, v)| format!("field {k}={v}")));
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    Some(sha_hex(&parts))
}

/// The host of an `https://host[/...]` or bare `host` value. A port, a user or another scheme is no host.
fn host_of(value: &str) -> Option<String> {
    let rest = match value.split_once("://") {
        Some(("https", rest)) => rest,
        Some(_) => return None,
        None => value,
    };
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    (!host.is_empty()
        && host.contains('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')))
    .then_some(host)
}

/// A granted path: exact, or everything under it when it ends in `/*`.
fn path_allowed(templates: &[String], path: &str) -> bool {
    templates.iter().any(|t| match t.strip_suffix("/*") {
        Some(under) => path
            .strip_prefix(under)
            .is_some_and(|rest| rest.starts_with('/')),
        None => t == path,
    })
}

fn texts(value: Option<&Value>, max: usize, each: usize) -> JobResult<Vec<String>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let list = value.as_array().ok_or_else(invalid)?;
    if list.len() > max {
        return Err(invalid());
    }
    list.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| s.len() <= each && !s.chars().any(char::is_control))
                .map(str::to_string)
                .ok_or_else(invalid)
        })
        .collect()
}

/// What an agent asked for, checked but for what only the vault knows.
#[derive(Debug, Clone)]
pub(super) struct Asked {
    pub terms: Terms,
    pub host: String,
    pub methods: Vec<String>,
    pub paths: Vec<String>,
    pub uses: u64,
}

impl Asked {
    /// Everything that makes one grant different from another.
    fn hash(&self, principal: &str, item: &str) -> String {
        let terms = serde_json::to_string(&self.terms).unwrap_or_default();
        sha_hex(&[
            "grant",
            principal,
            item,
            &self.host,
            &self.methods.join(","),
            &self.paths.join("\n"),
            &terms,
        ])
    }
}

fn parse_command(value: Option<&Value>) -> JobResult<CommandSpec> {
    let value = value.filter(|v| v.is_object()).ok_or_else(invalid)?;
    let one = |key: &str| {
        text(value, key)
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
            .map(str::to_string)
            .ok_or_else(invalid)
    };
    let mut spec = CommandSpec {
        program: one("program")?,
        args: texts(value.get("args"), 64, 4096)?,
        cwd: one("cwd")?,
        variable: one("variable")?,
        sha256: String::new(),
    };
    // A prompt that cannot show the whole command is not an approval of it.
    if spec.line().len() > SHOWN_CHARS || spec.line().chars().any(is_invisible) {
        return Err(invalid());
    }
    spec.sha256 = spec.pinned().hash().map_err(|_| invalid())?;
    Ok(spec)
}

/// What `fill` hands the host. The host types `secret` into `target` on `host` and keeps no copy.
pub struct FillRequest<'a> {
    pub host: &'a str,
    pub target: &'a str,
    pub item_id: &'a str,
    pub secret: &'a SecretString,
}

/// The host's way of typing a value where the agent cannot read it: the browser extension or the OS. The error is
/// a fixed code.
pub trait FillSink: Send + Sync {
    fn fill(&self, request: FillRequest<'_>) -> Result<(), &'static str>;
}

/// What a spent use needs.
struct Use {
    item_id: String,
    terms: Terms,
    host: String,
    receipt_id: String,
    epoch: u64,
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
fn utc(at: u64) -> String {
    let (days, rest) = (at / 86_400, at % 86_400);
    // Days from 1970-01-01, counting the year from March.
    let z = days + 719_468;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = z / 146_097 * 400 + yoe + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The one answer for a grant the caller may not use: missing, another's, spent, ended or voided all look alike.
fn no_grant() -> JobError {
    refuse("denied", "there is no such grant for this use")
}

pub(super) fn live(g: &StoredGrant, now: u64) -> bool {
    let idle = g
        .terms
        .idle_seconds
        .is_some_and(|limit| now.saturating_sub(g.last_used_at.unwrap_or(g.created_at)) > limit);
    g.grant.expires_at > now && g.grant.use_budget > 0 && !idle
}

/// Whether the agent still has the alias, item and field the grant was approved for.
pub(super) fn still_bound(inner: &Inner, g: &StoredGrant) -> bool {
    inner
        .data
        .principals
        .iter()
        .filter(|p| p.id == g.grant.principal_id)
        .flat_map(|p| &p.aliases)
        .any(|b| {
            b.alias == g.alias
                && b.item_id == g.grant.resource_id
                && b.secret_field == g.terms.field
        })
}

struct SpendTarget<'a> {
    principal: &'a str,
    grant_id: &'a str,
    kind: UseKind,
    method: &'a str,
    path: &'a str,
    epoch: u64,
}

/// Spends one use of `target.grant_id` for `target.principal` and writes the receipt, before anything is read or sent.
fn spend(vault: &Vault, inner: &mut Inner, now: u64, target: SpendTarget<'_>) -> JobResult<Use> {
    let SpendTarget {
        principal,
        grant_id,
        kind,
        method,
        path,
        epoch,
    } = target;
    let active = inner.data.principals.iter().any(|p| {
        p.id == principal && p.status == PrincipalStatus::Active && p.strikes < SUSPEND_AFTER
    });
    if !active {
        return Err(no_grant());
    }
    let at = inner
        .data
        .grants
        .iter()
        .position(|g| {
            g.grant.id == grant_id && g.grant.principal_id == principal && g.terms.kind == kind
        })
        .ok_or_else(no_grant)?;
    let Some(stored) = inner.data.grants.get(at) else {
        return Err(no_grant());
    };
    if !still_bound(inner, stored) {
        return Err(no_grant());
    }
    if !live(stored, now) || destination_of(vault, &stored.grant.resource_id) != stored.destination
    {
        return Err(no_grant());
    }
    // The proxy's own checks of the method and the path, made before a use is spent.
    if kind == UseKind::Proxy
        && !(stored.grant.allowed_methods.iter().any(|m| m == method)
            && path_allowed(&stored.grant.path_templates, path))
    {
        return Err(refuse("outside_grant", "the request is outside the grant"));
    }
    let used = Use {
        item_id: stored.grant.resource_id.clone(),
        terms: stored.terms.clone(),
        host: stored.grant.audience.clone(),
        receipt_id: String::new(),
        epoch,
    };
    let alias = stored.alias.clone();
    let receipt_id = add_receipt(
        inner,
        now,
        ReceiptSeed {
            principal_id: principal,
            request_id: "",
            task_id: grant_id,
            service: &alias,
            connector: "",
            action: kind.name(),
            target: &used.host,
            method,
            path,
            decision: Some("grant".to_string()),
            status: RStatus::Started,
        },
    )?;
    if let Some(g) = inner.data.grants.get_mut(at) {
        g.grant.use_budget = g.grant.use_budget.saturating_sub(1);
        g.last_used_at = Some(now);
    }
    inner.dirty_state = true;
    Ok(Use { receipt_id, ..used })
}

/// The credential, unless a lock, a revocation or a halt came after the use was spent.
fn read(
    access: &VaultAccess<'_>,
    epoch: &AtomicU64,
    epoch_at: u64,
    item: &str,
    field: &str,
) -> JobResult<SecretString> {
    access.with(|vault| {
        if epoch.load(Ordering::SeqCst) != epoch_at {
            return Err(no_grant());
        }
        vault.reveal(item, field).map_err(ve)
    })
}

/// The proxy's gate: the grant is looked at again for every request.
struct ProxyGate {
    core: Weak<Core>,
    handle: VaultHandle,
    principal: String,
    grant_id: String,
    open: Mutex<Vec<(String, String, String)>>,
}

impl Gate for ProxyGate {
    fn admit(&self, request: &Sent<'_>) -> Result<Credential, Refused> {
        let (method, path) = (request.method, request.path);
        let core = self.core.upgrade().ok_or("stopped")?;
        let access = self.handle.access();
        // Anything but a read is shown to the owner and approved by itself, every time.
        if !matches!(method, "GET" | "HEAD") {
            core.approved_write(&access, &self.principal, &self.grant_id, request)?;
        }
        let used = core
            .write(&access, |vault, inner, now| {
                if inner.data.halted {
                    return Err(halted());
                }
                let epoch = core.epoch.load(Ordering::SeqCst);
                spend(
                    vault,
                    inner,
                    now,
                    SpendTarget {
                        principal: &self.principal,
                        grant_id: &self.grant_id,
                        kind: UseKind::Proxy,
                        method,
                        path,
                        epoch,
                    },
                )
            })
            .map_err(|e| match e.code.as_str() {
                "locked" => "locked",
                "halted" => "halted",
                "outside_grant" => "outside_grant",
                _ => "denied",
            })
            .map_err(Refused::from)?;
        let secret = read(
            &access,
            &core.epoch,
            used.epoch,
            &used.item_id,
            &used.terms.field,
        )
        .map_err(|_| Refused::from("secret_unavailable"))?;
        lock(&self.open).push((method.to_string(), path.to_string(), used.receipt_id));
        Ok(Credential {
            header: used.terms.auth_header.clone(),
            prefix: used.terms.auth_prefix.clone(),
            secret: Zeroizing::new(secret.expose().to_string()),
        })
    }

    fn foreign(&self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let access = self.handle.access();
        // Locked: nothing is sent anyway.
        let _counted = core.write(&access, |_vault, inner, now| {
            strike(inner, &self.principal);
            core.end_if_suspended(inner, &self.principal);
            add_receipt(
                inner,
                now,
                ReceiptSeed {
                    principal_id: &self.principal,
                    request_id: "",
                    task_id: &self.grant_id,
                    service: "",
                    connector: "",
                    action: "proxy",
                    target: "",
                    method: "",
                    path: "",
                    decision: Some("unexpected_destination".to_string()),
                    status: RStatus::Denied,
                },
            )
        });
    }

    fn done(&self, method: &str, path: &str, status: Option<u16>) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let receipt = {
            let mut open = lock(&self.open);
            open.iter()
                .position(|(m, p, _)| m == method && p == path)
                .map(|at| open.remove(at).2)
        };
        if let Some(receipt) = receipt {
            let outcome = match status {
                Some(s) if (200..400).contains(&s) => RStatus::Ok,
                Some(_) => RStatus::UpstreamError,
                None => RStatus::TransportFailure,
            };
            core.finish(&self.handle.access(), &receipt, outcome, status);
        }
    }
}

impl Core {
    /// Spends the owner's approval of exactly this write, or files it for the owner and says so.
    fn approved_write(
        &self,
        access: &VaultAccess<'_>,
        principal: &str,
        grant_id: &str,
        request: &Sent<'_>,
    ) -> Result<(), Refused> {
        let body_hash = hex(Sha256::digest(request.body).as_slice());
        let hash = sha_hex(&[
            "write",
            grant_id,
            request.method,
            request.path,
            request.query,
            request.content_type,
            &body_hash,
        ]);
        let outcome = self.write(access, |_vault, inner, now| {
            if inner.data.halted {
                return Err(halted());
            }
            let grant = inner.data.grants.iter().find(|g| {
                g.grant.id == grant_id && g.grant.principal_id == principal && live(g, now)
            });
            let Some(grant) = grant else {
                return Err(no_grant());
            };
            if !grant
                .grant
                .allowed_methods
                .iter()
                .any(|m| m == request.method)
                || !path_allowed(&grant.grant.path_templates, request.path)
            {
                return Err(refuse("outside_grant", "the request is outside the grant"));
            }
            let (alias, host) = (grant.alias.clone(), grant.grant.audience.clone());
            let item = grant.grant.resource_id.clone();
            // The approval pays for one send.
            let approved = inner.pending.iter_mut().find(|p| {
                p.state == ReqState::Approved
                    && p.principal_id == principal
                    && p.plan_hash == hash
                    && p.grant_expires_at.is_some_and(|at| now < at)
                    && p.write.as_ref().is_some_and(|w| !w.spent)
            });
            if let Some(found) = approved {
                if let Some(write) = found.write.as_mut() {
                    write.spent = true;
                }
                return Ok(None);
            }
            let waiting = inner.pending.iter().find(|p| {
                p.state == ReqState::Pending && p.principal_id == principal && p.plan_hash == hash
            });
            if let Some(p) = waiting {
                return Ok(Some(p.request_id.clone()));
            }
            let open = inner
                .pending
                .iter()
                .filter(|p| p.state == ReqState::Pending && p.principal_id == principal)
                .count();
            if open >= PENDING_PER_PRINCIPAL || inner.pending.len() >= PENDING_TOTAL {
                return Err(refuse("rate_limited", "too many requests are waiting"));
            }
            let request_id = random_hex("rq_", 16)?;
            let (query, all_query) = shown(request.query);
            let (body, all_body) = match std::str::from_utf8(request.body) {
                Ok(text) => shown(text),
                Err(_) => (String::new(), false),
            };
            inner.pending.push(Pending {
                request_id: request_id.clone(),
                principal_id: principal.to_string(),
                alias,
                resource_id: item,
                connector: "proxy".to_string(),
                action: "proxy_write".to_string(),
                host,
                method: request.method.to_string(),
                path: clean_text(request.path, 512),
                exact: true,
                claimed_target: None,
                reason: "(a request through the proxy states no reason)".to_string(),
                task_id: grant_id.to_string(),
                requested_seconds: None,
                plan_hash: hash.clone(),
                created_at: now,
                expires_at: now.saturating_add(PENDING_TTL_SECS),
                state: ReqState::Pending,
                settled_at: 0,
                grant_expires_at: None,
                once: None,
                ssh: false,
                asked: None,
                grant_id: None,
                lines: Vec::new(),
                write: Some(Box::new(Write {
                    query,
                    complete: all_query && all_body,
                    body,
                    content_type: clean_text(request.content_type, 120),
                    spent: false,
                })),
            });
            Ok(Some(request_id))
        });
        match outcome {
            Ok(None) => Ok(()),
            Ok(Some(request_id)) => Err(Refused {
                code: "approval_required",
                approval: Some((request_id.clone(), matching_code(&request_id, &hash))),
            }),
            Err(e) => Err(match e.code.as_str() {
                "locked" => "locked",
                "halted" => "halted",
                "outside_grant" => "outside_grant",
                "rate_limited" => "rate_limited",
                _ => "denied",
            }
            .into()),
        }
    }

    pub(super) fn finish(
        &self,
        access: &VaultAccess<'_>,
        receipt_id: &str,
        status: RStatus,
        http_status: Option<u16>,
    ) {
        let written = self.write(access, |_vault, inner, _now| {
            update_receipt(inner, receipt_id, status, http_status);
            Ok(())
        });
        if written.is_err() {
            lock(&self.inner).deferred.push(Deferred {
                receipt_id: receipt_id.to_string(),
                status,
                http_status,
            });
        }
    }

    /// Stops the proxies of grants `keep` answers false for.
    /// Proxies stop and minted tokens are revoked for every grant `keep` answers false for.
    pub(super) fn drop_proxies(&self, keep: impl Fn(&str) -> bool) {
        lock(&self.proxies).retain(|grant_id, _| keep(grant_id));
        // Dropping the sender wakes the thread that holds the token, which revokes it.
        lock(&self.tokens).retain(|(grant_id, _)| keep(grant_id));
    }

    /// A suspended agent's proxies and tokens end with its suspension.
    pub(super) fn end_if_suspended(&self, inner: &Inner, principal: &str) {
        let suspended = inner
            .data
            .principals
            .iter()
            .any(|p| p.id == principal && p.strikes >= SUSPEND_AFTER);
        if suspended {
            self.drop_proxies(|id| {
                !inner
                    .data
                    .grants
                    .iter()
                    .any(|g| g.grant.id == id && g.grant.principal_id == principal)
            });
        }
    }

    /// Persists active minted token leases in a sealed vault local record so a restart or crash revokes
    /// leftover tokens at GitHub instead of leaving their 1-hour expiry running (ISS-16).
    fn record_token_lease(
        &self,
        access: &VaultAccess<'_>,
        grant_id: &str,
        token: &str,
        expires_at: u64,
    ) {
        let now = (self.clock)();
        let _ = access.with(|vault| {
            let mut leases: Vec<PersistedLease> = vault
                .local_record(TOKEN_LEASES_RECORD)
                .ok()
                .flatten()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            leases.retain(|lease| lease.expires_at > now);
            leases.push(PersistedLease {
                grant_id: grant_id.to_string(),
                token: token.to_string(),
                expires_at,
            });
            if let Ok(bytes) = serde_json::to_vec(&leases) {
                let _ = vault.set_local_record(TOKEN_LEASES_RECORD, Some(&bytes));
            }
            Ok(())
        });
    }

    /// Removes persisted token leases for grants that were explicitly revoked or aborted.
    fn remove_token_leases(&self, access: &VaultAccess<'_>, drop_grant: impl Fn(&str) -> bool) {
        let _ = access.with(|vault| {
            let Some(bytes) = vault.local_record(TOKEN_LEASES_RECORD).ok().flatten() else {
                return Ok(());
            };
            let mut leases: Vec<PersistedLease> =
                serde_json::from_slice(&bytes).unwrap_or_default();
            let before = leases.len();
            leases.retain(|lease| !drop_grant(&lease.grant_id));
            if leases.len() != before {
                if leases.is_empty() {
                    let _ = vault.set_local_record(TOKEN_LEASES_RECORD, None);
                } else if let Ok(encoded) = serde_json::to_vec(&leases) {
                    let _ = vault.set_local_record(TOKEN_LEASES_RECORD, Some(&encoded));
                }
            }
            Ok(())
        });
    }

    /// Reads and clears leftover token leases from an already-locked unlocked vault, spawning a
    /// background revocation pass when any are present.
    pub(super) fn reconcile_leases_in_vault(&self, vault: &mut Vault) {
        let found: Vec<PersistedLease> = vault
            .local_record(TOKEN_LEASES_RECORD)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if found.is_empty() {
            return;
        }
        let _ = vault.set_local_record(TOKEN_LEASES_RECORD, None);
        let upstream = self.upstream();
        let _ = std::thread::Builder::new()
            .name("vault-token-reconcile".into())
            .spawn(move || {
                for lease in found {
                    let token = Zeroizing::new(lease.token);
                    let _ = revoke_github_token(&*upstream, &token);
                }
            });
    }

    /// Reconciles any token leases left on disk by an earlier process run: revokes them in the background
    /// and clears the sealed record. Safe to call repeatedly; runs once per startup when the vault opens.
    pub fn reconcile_persisted_token_leases(&self, access: &VaultAccess<'_>) {
        let _ = access.with(|vault| {
            if vault.is_unlocked() {
                self.reconcile_leases_in_vault(vault);
            }
            Ok(())
        });
    }

    /// Revokes `token` at the service when its time is up, or at once when its grant ends or the vault locks.
    /// Also persisted in the vault's sealed `agent-token-leases` record so a restart revokes leftovers.
    fn hold_token(&self, grant_id: &str, token: Zeroizing<String>) {
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let upstream = self.upstream();
        let life = self.token_life();
        let spawned = std::thread::Builder::new()
            .name("vault-token".into())
            .spawn(move || {
                // Either way the wait is over: the time passed or the sender is gone.
                let _waited = ended.recv_timeout(life);
                // A failed revocation leaves the service's own expiry.
                let _revoked = revoke_github_token(&*upstream, &token);
            });
        if spawned.is_ok() {
            lock(&self.tokens).push((grant_id.to_string(), end));
        }
    }

    pub(super) fn grant_method(
        self: &Arc<Self>,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        let agent = caller.channel == Channel::Agent;
        if !agent && caller.channel != Channel::Window {
            return Err(forbidden());
        }
        if agent {
            self.signed(access, caller, method, params)?;
        }
        match method {
            "vault.grant.request" if agent => self.grant_request(access, caller, params),
            "vault.grant.proxy" if agent => self.grant_proxy(access, caller, params),
            "vault.grant.token" if agent => self.grant_token(access, caller, params),
            "vault.grant.run" if agent => self.grant_run(access, caller, params),
            "vault.grant.fill" if agent => self.grant_fill(access, caller, params),
            "vault.grant.list" => self.grants(access, caller, None),
            "vault.grant.show" => {
                let id = ident(params, "grant_id", 128)?.to_string();
                self.grants(access, caller, Some(id))
            }
            "vault.grant.revoke" => self.grant_revoke(access, caller, params),
            "vault.grant.log" => self.grant_log(access, caller, params),
            "vault.grant.request"
            | "vault.grant.proxy"
            | "vault.grant.token"
            | "vault.grant.run"
            | "vault.grant.fill" => Err(forbidden()),
            _ => Err(refuse("unknown_method", "unknown method")),
        }
    }

    fn grant_request(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let service = ident(params, "service", 64)?.to_string();
        let kind = text(params, "use")
            .and_then(UseKind::parse)
            .ok_or_else(invalid)?;
        if kind == UseKind::Call {
            // A typed connector action keeps its one request method.
            return self.request(access, caller, params);
        }
        let task_id = ident(params, "task_id", 128)?.to_string();
        let reason = clean_text(text(params, "reason").ok_or_else(invalid)?, 300);
        let reason = if reason.is_empty() {
            "(no reason given)".to_string()
        } else {
            reason
        };
        let requested =
            opt_u64(params, "duration_seconds")?.map(|s| s.clamp(1, DEFAULT_GRANT_SECONDS));
        let uses = opt_u64(params, "uses")?
            .map_or(kind.default_uses(), |n| n.clamp(1, kind.default_uses()));
        let mut terms = Terms {
            kind,
            field: String::new(),
            idle_seconds: opt_u64(params, "idle_seconds")?.filter(|s| *s > 0),
            ..Terms::default()
        };
        let named_host = text(params, "host").map(str::to_ascii_lowercase);
        let mut methods = Vec::new();
        let mut paths = Vec::new();
        match kind {
            UseKind::Proxy => {
                methods = texts(params.get("methods"), 6, 7)?;
                if methods.is_empty() {
                    methods = vec!["GET".to_string()];
                }
                // Anything but GET and HEAD is approved again for each request (`ProxyGate`).
                if !methods.iter().all(|m| {
                    matches!(
                        m.as_str(),
                        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE"
                    )
                }) {
                    return Err(invalid());
                }
                paths = texts(params.get("paths"), 16, 512)?;
                let ok = |p: &String| {
                    let fixed = p.strip_suffix('*').unwrap_or(p);
                    safe_target(fixed)
                        && !fixed.contains(['?', '*'])
                        && (!p.ends_with('*') || fixed.ends_with('/'))
                };
                if paths.is_empty() || !paths.iter().all(ok) {
                    return Err(invalid());
                }
                let header = text(params, "auth_header").unwrap_or("authorization");
                let header = header.to_ascii_lowercase();
                if !CREDENTIAL_HEADERS.contains(&header.as_str()) {
                    return Err(invalid());
                }
                terms.auth_header = header;
                terms.auth_prefix = match text(params, "auth_prefix") {
                    Some(p @ ("" | "Bearer " | "token " | "Basic ")) => p.to_string(),
                    Some(_) => return Err(invalid()),
                    None if terms.auth_header == "authorization" => "Bearer ".to_string(),
                    None => String::new(),
                };
            }
            UseKind::Token => {
                let permissions = params.get("permissions").and_then(Value::as_object);
                for (name, level) in permissions.ok_or_else(invalid)? {
                    let level = level.as_str().filter(|l| matches!(*l, "read" | "write"));
                    if !is_ident(name, 64) || terms.permissions.len() >= 16 {
                        return Err(invalid());
                    }
                    terms
                        .permissions
                        .insert(name.clone(), level.ok_or_else(invalid)?.to_string());
                }
                terms.repositories = texts(params.get("repositories"), 32, 100)?;
                if terms.permissions.is_empty()
                    || !terms.repositories.iter().all(|r| is_ident(r, 100))
                {
                    return Err(invalid());
                }
            }
            UseKind::Run => terms.command = Some(parse_command(params.get("command"))?),
            UseKind::Fill => {
                terms.fill_target = Some(
                    text(params, "target")
                        .filter(|t| is_target(t))
                        .ok_or_else(invalid)?
                        .to_string(),
                );
            }
            UseKind::Call => return Err(invalid()),
        }
        self.write(access, |vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            if !self.may_hold_grants(&rec) {
                return Ok(answer("denied", None, None, Some("repair_required"), None));
            }
            if !rate_take(inner, format!("{}:heavy", rec.id), now, HEAVY_PER_WINDOW) {
                return Ok(answer(
                    "unavailable",
                    None,
                    None,
                    Some("rate_limited"),
                    None,
                ));
            }
            let denied = || Ok(answer("denied", None, None, Some("denied"), None));
            // An alias this agent does not have answers as one that does not exist.
            let Some(binding) = rec.aliases.iter().find(|b| b.alias == service).cloned() else {
                return denied();
            };
            let Ok(item) = vault.get(&binding.item_id) else {
                return denied();
            };
            let mut terms = terms.clone();
            terms.field = binding.secret_field.clone();
            let mut hosts: Vec<String> = item.origins.iter().filter_map(|o| host_of(o)).collect();
            hosts.extend(
                ["url", "host"]
                    .iter()
                    .filter_map(|k| item.fields.get(*k))
                    .filter_map(|v| host_of(v)),
            );
            if let Some(connector) = self.gateway.connector(&binding.connector) {
                hosts.extend(connector.actions().iter().map(|a| a.host.clone()));
            }
            let host = match kind {
                UseKind::Token => {
                    if binding.connector != "github" {
                        return Ok(answer("invalid_request", None, None, Some("invalid"), None));
                    }
                    "api.github.com".to_string()
                }
                // A command's destination is the command itself.
                UseKind::Run => String::new(),
                _ => {
                    let Some(host) = named_host.clone().or_else(|| hosts.first().cloned()) else {
                        return Ok(answer(
                            "invalid_request",
                            None,
                            None,
                            Some("no_destination"),
                            None,
                        ));
                    };
                    if !hosts.contains(&host) {
                        strike(inner, &rec.id);
                        self.end_if_suspended(inner, &rec.id);
                        add_receipt(
                            inner,
                            now,
                            ReceiptSeed {
                                principal_id: &rec.id,
                                request_id: "",
                                task_id: &task_id,
                                service: &service,
                                connector: &binding.connector,
                                action: kind.name(),
                                target: &sanitise(&host),
                                method: "",
                                path: "",
                                decision: Some("unexpected_destination".to_string()),
                                status: RStatus::Denied,
                            },
                        )?;
                        return denied();
                    }
                    host
                }
            };
            let asked = Asked {
                terms,
                host,
                methods: methods.clone(),
                paths: paths.clone(),
                uses,
            };
            let hash = asked.hash(&rec.id, &binding.item_id);
            let existing = inner.data.grants.iter().find(|g| {
                g.grant.principal_id == rec.id
                    && g.plan_hash == hash
                    && live(g, now)
                    && destination_of(vault, &g.grant.resource_id) == g.destination
            });
            if let Some(g) = existing {
                let mut out = answer("ok", None, None, None, Some(g.grant.expires_at));
                out["grant_id"] = json!(g.grant.id);
                return Ok(out);
            }
            let facts = PlanFacts {
                connector: binding.connector.clone(),
                action: kind.name().to_string(),
                host: asked.host.clone(),
                method: asked.methods.join(" "),
                path: match &asked.terms.command {
                    Some(command) => command.line(),
                    None => asked.paths.join(" "),
                },
                exact: true,
            };
            let filed = file_pending(
                inner,
                now,
                Filing {
                    rec: &rec,
                    binding: &binding,
                    facts: facts.clone(),
                    claimed_target: None,
                    reason: reason.clone(),
                    task_id: &task_id,
                    requested_seconds: requested,
                    hash: hash.clone(),
                    once: None,
                    asked: Some(asked),
                },
            );
            let (request_id, expires_at) = match filed {
                Ok(found) => found,
                Err(code) => return Ok(answer("unavailable", None, None, Some(code), None)),
            };
            let receipt = add_receipt(
                inner,
                now,
                ReceiptSeed {
                    principal_id: &rec.id,
                    request_id: &request_id,
                    task_id: &task_id,
                    service: &service,
                    connector: &facts.connector,
                    action: &facts.action,
                    target: &facts.host,
                    method: "",
                    path: "",
                    decision: Some("approval_required".to_string()),
                    status: RStatus::ApprovalRequired,
                },
            )?;
            let mut out = answer(
                "approval_required",
                Some(&request_id),
                Some(&receipt),
                None,
                Some(expires_at),
            );
            out["code"] = json!(matching_code(&request_id, &hash));
            Ok(out)
        })
    }

    /// Spends one use of the grant in `params` for the agent on this connection.
    fn take(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        grant_id: &str,
        kind: UseKind,
        check: impl Fn(&Terms) -> bool,
    ) -> JobResult<Use> {
        self.write(access, |vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            if !self.may_hold_grants(&rec) {
                return Err(repair_required());
            }
            if !rate_take(inner, format!("{}:heavy", rec.id), now, HEAVY_PER_WINDOW) {
                return Err(refuse("rate_limited", "too many requests"));
            }
            let fits = inner
                .data
                .grants
                .iter()
                .filter(|g| g.grant.principal_id == rec.id && g.grant.id == grant_id)
                .all(|g| check(&g.terms));
            if !fits {
                return Err(no_grant());
            }
            let epoch = self.epoch.load(Ordering::SeqCst);
            spend(
                vault,
                inner,
                now,
                SpendTarget {
                    principal: &rec.id,
                    grant_id,
                    kind,
                    method: "",
                    path: "",
                    epoch,
                },
            )
        })
    }

    fn grant_proxy(
        self: &Arc<Self>,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let grant_id = ident(params, "grant_id", 128)?.to_string();
        let handle = self
            .vault_handle()
            .ok_or_else(|| refuse("unavailable", "the vault is not attached"))?;
        let epoch = self.epoch.load(Ordering::SeqCst);
        let (principal, host, expires_at) = self.write(access, |vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            if !self.may_hold_grants(&rec) {
                return Err(repair_required());
            }
            inner
                .data
                .grants
                .iter()
                .find(|g| {
                    g.grant.id == grant_id
                        && g.grant.principal_id == rec.id
                        && g.terms.kind == UseKind::Proxy
                        && live(g, now)
                        && still_bound(inner, g)
                        && destination_of(vault, &g.grant.resource_id) == g.destination
                })
                .map(|g| (rec.id.clone(), g.grant.audience.clone(), g.grant.expires_at))
                .ok_or_else(no_grant)
        })?;
        let token = Zeroizing::new(random_hex("wp_", 24)?);
        let gate = Arc::new(ProxyGate {
            core: Arc::downgrade(self),
            handle,
            principal,
            grant_id: grant_id.clone(),
            open: Mutex::new(Vec::new()),
        });
        let proxy = Proxy::start(&host, &token, gate, Arc::clone(&self.upstream()))
            .map_err(|_| refuse("unavailable", "the proxy could not start"))?;
        let address = proxy.address().to_string();
        // One proxy per grant: a second ask replaces the first, whose token stops working.
        let mut proxies = lock(&self.proxies);
        if self.epoch.load(Ordering::SeqCst) != epoch {
            return Err(no_grant());
        }
        proxies.insert(grant_id, proxy);
        Ok(json!({
            "status": "ok",
            "address": format!("http://{address}"),
            "token": token.as_str(),
            "host": host,
            "expires_at": expires_at,
        }))
    }

    fn grant_token(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let grant_id = ident(params, "grant_id", 128)?.to_string();
        let used = self.take(access, caller, &grant_id, UseKind::Token, |_| true)?;
        let ids = access.with(|vault| {
            let item = vault.get(&used.item_id).map_err(ve)?;
            Ok((
                item.fields.get("app_id").cloned().unwrap_or_default(),
                item.fields
                    .get("installation_id")
                    .cloned()
                    .unwrap_or_default(),
            ))
        });
        let minted = ids.and_then(|(app_id, installation_id)| {
            let key = read(
                access,
                &self.epoch,
                used.epoch,
                &used.item_id,
                &used.terms.field,
            )?;
            let scope = GithubScope {
                app_id,
                installation_id,
                permissions: used.terms.permissions.clone(),
                repositories: used.terms.repositories.clone(),
            };
            github_installation_token(&*self.upstream(), &scope, key.expose(), (self.clock)())
                .map_err(|_| refuse("upstream_error", "the service did not mint a token"))
        });
        match minted {
            Ok(minted) => {
                self.finish(access, &used.receipt_id, RStatus::Ok, Some(201));
                let life = self.token_life().as_secs();
                let ends = (self.clock)().saturating_add(life);
                let answer = json!({
                    "status": "ok",
                    "token": minted.token.as_str(),
                    "token_expires_at": utc(ends),
                    "token_lifetime_seconds": life,
                });
                self.record_token_lease(access, &grant_id, minted.token.as_str(), ends);
                self.hold_token(&grant_id, minted.token);
                // A lock or a revocation while it was minted ends it now.
                if self.epoch.load(Ordering::SeqCst) != used.epoch {
                    self.drop_proxies(|id| id != grant_id);
                    self.remove_token_leases(access, |id| id == grant_id);
                    return Err(no_grant());
                }
                Ok(answer)
            }
            Err(e) => {
                self.finish(access, &used.receipt_id, RStatus::UpstreamError, None);
                Err(e)
            }
        }
    }

    fn grant_run(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let grant_id = ident(params, "grant_id", 128)?.to_string();
        let used = self.take(access, caller, &grant_id, UseKind::Run, |terms| {
            // A command that changed since it was approved is not run and costs no use.
            terms
                .command
                .as_ref()
                .is_some_and(|c| c.pinned().hash().is_ok_and(|h| h == c.sha256))
        })?;
        let command = used.terms.command.clone().ok_or_else(no_grant)?;
        let out = read(
            access,
            &self.epoch,
            used.epoch,
            &used.item_id,
            &used.terms.field,
        )
        .and_then(|secret| {
            let stopped = || self.epoch.load(Ordering::SeqCst) != used.epoch;
            command
                .pinned()
                .run(&command.sha256, secret.expose(), RUN_TIMEOUT, &stopped)
                .map_err(|_| refuse("unavailable", "the approved command could not be run"))
        });
        match out {
            Ok(out) => {
                self.finish(access, &used.receipt_id, RStatus::Ok, None);
                let mut answer = json!({
                    "status": "ok",
                    "exit_code": out.exit_code,
                    "timed_out": out.timed_out,
                });
                if used.terms.show_output {
                    answer["stdout"] = json!(out.stdout);
                    answer["stderr"] = json!(out.stderr);
                    answer["truncated"] = json!(out.truncated);
                }
                Ok(answer)
            }
            Err(e) => {
                self.finish(access, &used.receipt_id, RStatus::Unavailable, None);
                Err(e)
            }
        }
    }

    fn grant_fill(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let grant_id = ident(params, "grant_id", 128)?.to_string();
        let target = text(params, "target")
            .filter(|t| is_target(t))
            .ok_or_else(invalid)?
            .to_string();
        let sink = self
            .fill_sink()
            .ok_or_else(|| refuse("no_filler", "nothing here can fill a field"))?;
        let used = self.take(access, caller, &grant_id, UseKind::Fill, |terms| {
            terms.fill_target.as_deref() == Some(target.as_str())
        })?;
        let filled = read(
            access,
            &self.epoch,
            used.epoch,
            &used.item_id,
            &used.terms.field,
        )
        .and_then(|secret| {
            sink.fill(FillRequest {
                host: &used.host,
                target: &target,
                item_id: &used.item_id,
                secret: &secret,
            })
            .map_err(|code| refuse(code, "the field was not filled"))
        });
        match filled {
            Ok(()) => {
                self.finish(access, &used.receipt_id, RStatus::Ok, None);
                Ok(json!({ "status": "filled" }))
            }
            Err(e) => {
                self.finish(access, &used.receipt_id, RStatus::Unavailable, None);
                Err(e)
            }
        }
    }

    /// `list` and `show`. An agent sees its own grants, the window every one.
    fn grants(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        one: Option<String>,
    ) -> JobResult<Value> {
        self.write(access, |vault, inner, now| {
            let own = self.scope(inner, caller, now)?;
            let grants: Vec<Value> = inner
                .data
                .grants
                .iter()
                .filter(|g| own.as_deref().is_none_or(|p| g.grant.principal_id == p))
                .filter(|g| one.as_deref().is_none_or(|id| g.grant.id == id))
                .map(|g| {
                    let agent = inner
                        .data
                        .principals
                        .iter()
                        .find(|p| p.id == g.grant.principal_id)
                        .map(|p| p.display_name.clone());
                    json!({
                        "grant_id": g.grant.id,
                        "principal_id": g.grant.principal_id,
                        "agent": agent,
                        "service": g.alias,
                        "use": g.terms.kind.name(),
                        "tier": g.terms.kind.tier(),
                        "field": g.terms.field,
                        "host": g.grant.audience,
                        "methods": g.grant.allowed_methods,
                        "paths": g.grant.path_templates,
                        "command": g.terms.command.as_ref().map(CommandSpec::line),
                        "command_sha256": g.terms.command.as_ref().map(|c| c.sha256.clone()),
                        "starts_at": g.created_at,
                        "expires_at": g.grant.expires_at,
                        "idle_seconds": g.terms.idle_seconds,
                        "uses_left": g.grant.use_budget,
                        "last_used_at": g.last_used_at,
                        "output": (g.terms.kind == UseKind::Run).then_some(g.terms.show_output),
                        "token_lifetime_seconds": (g.terms.kind == UseKind::Token)
                            .then(|| self.token_life().as_secs()),
                        "writes_ask_again": (g.terms.kind == UseKind::Proxy).then_some(true),
                        "reason": g.reason,
                        "approval": g.approval.as_ref().map(|a| json!({
                            "method": a.method,
                            "at": a.at,
                            "code": a.code,
                            "statement": a.statement,
                            "signed": a.signature.is_some(),
                        })),
                        "active": live(g, now)
                            && still_bound(inner, g)
                            && destination_of(vault, &g.grant.resource_id) == g.destination,
                    })
                })
                .collect();
            match &one {
                Some(_) => grants.into_iter().next().ok_or_else(no_grant),
                None => Ok(json!({ "grants": grants })),
            }
        })
    }

    /// `None` for the window (everything), the agent's own id for an agent.
    fn scope(&self, inner: &mut Inner, caller: &Caller<'_>, now: u64) -> JobResult<Option<String>> {
        if caller.channel == Channel::Agent {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            if !self.may_hold_grants(&rec) {
                return Err(repair_required());
            }
            Ok(Some(rec.id))
        } else if inner.bindings.contains_key(&caller.conn) {
            Err(forbidden())
        } else {
            Ok(None)
        }
    }

    /// Revoke one grant, or `all` of those in scope. Giving access up needs no owner check.
    fn grant_revoke(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let one = opt_ident(params, "grant_id", 128)?;
        let all = params.get("all").and_then(Value::as_bool) == Some(true);
        if one.is_some() == all {
            return Err(invalid());
        }
        // An agent may also end its own pairing: it only gives up.
        let pairing = params.get("pairing").and_then(Value::as_bool) == Some(true);
        if pairing && !(all && caller.channel == Channel::Agent) {
            return Err(invalid());
        }
        let removed = self.write(access, |_vault, inner, now| {
            let own = self.scope(inner, caller, now)?;
            let gone: Vec<String> = inner
                .data
                .grants
                .iter()
                .filter(|g| own.as_deref().is_none_or(|p| g.grant.principal_id == p))
                .filter(|g| all || one.as_deref() == Some(g.grant.id.as_str()))
                .map(|g| g.grant.id.clone())
                .collect();
            if gone.is_empty() && !all {
                return Err(no_grant());
            }
            // A call already decided on one of these may not read its secret.
            self.epoch.fetch_add(1, Ordering::SeqCst);
            inner.data.grants.retain(|g| !gone.contains(&g.grant.id));
            inner.dirty_state = true;
            if let Some(own) = own.as_deref().filter(|_| pairing) {
                if let Some(rec) = inner.data.principals.iter_mut().find(|p| p.id == own) {
                    rec.status = PrincipalStatus::Revoked;
                    rec.revoked_at = Some(now);
                }
                for p in inner.pending.iter_mut().filter(|p| p.principal_id == own) {
                    p.state = ReqState::Cancelled;
                    p.settled_at = now;
                }
                inner.bindings.retain(|_, b| b.principal != own);
            }
            Ok(gone)
        })?;
        self.drop_proxies(|id| !removed.iter().any(|g| g == id));
        if !removed.is_empty() {
            self.remove_token_leases(access, |id| removed.iter().any(|g| g == id));
        }
        Ok(json!({ "status": "revoked", "revoked": removed.len(), "pairing_removed": pairing }))
    }

    /// The receipts, newest first, each chained to the one before. With `verify`, whether the chain holds.
    fn grant_log(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let limit = opt_u64(params, "limit")?.unwrap_or(50).clamp(1, 500) as usize;
        let verify = params.get("verify").and_then(Value::as_bool) == Some(true);
        self.write(access, |_vault, inner, now| {
            let own = self.scope(inner, caller, now)?;
            let entries: Vec<Value> = inner
                .receipts
                .iter()
                .rev()
                .filter(|r| own.as_deref().is_none_or(|p| r.principal_id == p))
                .take(limit)
                .map(|r| {
                    let mut entry = receipt_json(r, caller.channel == Channel::Agent);
                    entry["chain"] = json!(r.chain);
                    entry
                })
                .collect();
            let mut out = json!({ "entries": entries });
            if verify {
                out["verified"] = json!(chain_holds(&inner.receipts));
            }
            Ok(out)
        })
    }
}

/// One denial or unexpected destination against an agent.
pub(super) fn strike(inner: &mut Inner, principal: &str) {
    let Some(rec) = inner.data.principals.iter_mut().find(|p| p.id == principal) else {
        return;
    };
    rec.strikes = rec.strikes.saturating_add(1);
    inner.dirty_state = true;
    if rec.strikes >= SUSPEND_AFTER {
        for p in inner.pending.iter_mut() {
            if p.principal_id == principal && p.state == ReqState::Pending {
                p.state = ReqState::Cancelled;
            }
        }
    }
}

pub(super) struct GrantIssue {
    pub(super) id: String,
    pub(super) expires_at: u64,
    pub(super) uses: u64,
    pub(super) now: u64,
    pub(super) destination: Option<String>,
    pub(super) approval: StoredApproval,
}

/// A grant from an approved request.
pub(super) fn grant_from(
    pending: &Pending,
    asked: &Asked,
    issue: GrantIssue,
) -> JobResult<StoredGrant> {
    let GrantIssue {
        id,
        expires_at,
        uses,
        now,
        destination,
        approval,
    } = issue;
    Ok(StoredGrant {
        grant: Grant {
            id,
            principal_id: pending.principal_id.clone(),
            resource_id: pending.resource_id.clone(),
            operation: Operation::ConnectorCall,
            audience: asked.host.clone(),
            allowed_methods: asked.methods.clone(),
            path_templates: asked.paths.clone(),
            expires_at,
            use_budget: u32::try_from(uses).map_err(|_| invalid())?,
            approval_mode: ApprovalMode::Standing,
            policy_version: POLICY_VERSION,
            max_response_bytes: GRANT_MAX_RESPONSE_BYTES,
            network_profile: "public-https".to_string(),
        },
        alias: pending.alias.clone(),
        plan_hash: pending.plan_hash.clone(),
        created_at: now,
        last_used_at: None,
        terms: asked.terms.clone(),
        reason: pending.reason.clone(),
        approval: Some(approval),
        destination,
    })
}
