//! Specialists and their classes of data: the specialist book (identity revisions, tools, grants,
//! activity, artifacts) and the gates of the health, finance and people tools. The switches are read
//! from the owner-only [`protected_store`]; an identity or a grant change needs a signed owner
//! check. The book is one private file under the host's state folder ([`super::set_host_names`]);
//! without a folder every operation is refused `storage`.

use super::{
    Call, Origin, Refusal, Requester, Result, app_name, approval_sig, protected_store,
    settings::Settings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SWITCH_DOMAINS: &str = "agentDomains";
pub const SWITCH_CLOUD_HEALTH: &str = "agentDomainsCloudHealth";
pub const SWITCH_CLOUD_FINANCE: &str = "agentDomainsCloudFinance";
pub const SWITCH_SPECIALISTS: &str = "agentSpecialists";
pub const SWITCH_MEMORY_SCOPED: &str = "agentMemoryScoped";
pub const SWITCH_RULE_CONFIRM: &str = "ruleDeviceConfirm";

pub const STAMP_SPECIALIST: &str = "specialist";
pub const STAMP_PRINCIPAL: &str = "principal";

const MAX_SPECIALISTS: usize = 32;
const MAX_ACTIVITY: usize = 200;
const MAX_ARTIFACTS: usize = 500;
const MAX_IDENTITY_BYTES: usize = 16 * 1024;
const MAX_NAME_CHARS: usize = 60;
const FILE: &str = "specialists.json";

pub fn switch_on(key: &str) -> bool {
    protected_store::flag(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Health,
    Finance,
    People,
}

impl Domain {
    pub fn grant(self) -> &'static str {
        match self {
            Domain::Health => "health.read",
            Domain::Finance => "finance.read",
            Domain::People => "people.read",
        }
    }

    pub fn of_tool(tool: &str) -> Option<Domain> {
        match tool.split('.').next()? {
            "health" => Some(Domain::Health),
            "finance" => Some(Domain::Finance),
            "people" | "household" => Some(Domain::People),
            _ => None,
        }
    }

    pub fn cloud_switch(self) -> Option<&'static str> {
        match self {
            Domain::Health => Some(SWITCH_CLOUD_HEALTH),
            Domain::Finance => Some(SWITCH_CLOUD_FINANCE),
            Domain::People => None,
        }
    }
}

fn wrong_door() -> Refusal {
    Refusal::new(
        "not_local",
        "the health, finance and people tools are offered to a specialist run on this computer only",
    )
}

pub fn gate_read(settings: &Settings, call: &Call, args: &Value) -> Result<(Domain, String)> {
    if call.origin != Origin::Local {
        return Err(wrong_door());
    }
    settings.require_agent_memory()?;
    if call.requester != Requester::Agent {
        return Err(Refusal::new(
            "agent_only",
            format!(
                "these tools run only inside a specialist run {} started itself",
                app_name()
            ),
        ));
    }
    if !switch_on(SWITCH_DOMAINS) {
        return Err(Refusal::new(
            "domains_off",
            "the health, finance and people tools are switched off",
        ));
    }
    let domain = Domain::of_tool(&call.tool)
        .ok_or_else(|| Refusal::new("not_built", format!("{} is not a domain tool", call.tool)))?;
    if let Some(cloud) = domain.cloud_switch()
        && !switch_on(cloud)
    {
        return Err(Refusal::new(
            "class_not_shared",
            "this class of data is not switched on for a cloud model",
        ));
    }
    let id = args[STAMP_SPECIALIST]
        .as_str()
        .filter(|id| plain_id(id))
        .ok_or_else(|| {
            Refusal::new(
                "no_specialist",
                "only a specialist that holds the grant may read this",
            )
        })?;
    may_read(id, domain)?;
    check_principal(args)?;
    Ok((domain, id.to_string()))
}

pub fn gate_control(call: &Call) -> Result<()> {
    if call.origin != Origin::Local {
        return Err(wrong_door());
    }
    match call.requester {
        Requester::Unidentified => Ok(()),
        _ => Err(Refusal::new(
            "own_surface_only",
            format!(
                "the control verbs are served to {}'s own screens only, never to an agent run or a chat",
                app_name()
            ),
        )),
    }
}

pub fn check_principal(args: &Value) -> Result<()> {
    let own = args[STAMP_PRINCIPAL].as_str().unwrap_or("");
    for key in ["subject", "person", "household", "owner", "member"] {
        if let Some(named) = args.get(key)
            && (named.as_str() != Some(own) || own.is_empty())
        {
            return Err(Refusal::new(
                "wrong_person",
                "a run reads its own subject only; another person's or household's id is refused",
            ));
        }
    }
    Ok(())
}

pub fn scrub_model_args(args: &mut serde_json::Map<String, Value>) {
    for key in [
        STAMP_SPECIALIST,
        STAMP_PRINCIPAL,
        "scope",
        "namespace",
        "grants",
    ] {
        args.remove(key);
    }
}

pub fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn digest_of(parts: &[&[u8]]) -> String {
    let mut bytes = Vec::new();
    for part in parts {
        bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
        bytes.extend_from_slice(part);
    }
    rightkit_fs::digest::hex(&rightkit_crypto::sha256(&bytes))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub rev: u32,
    pub text: String,
    pub digest: String,
    pub at_ms: u64,
    #[serde(default)]
    pub confirmed_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Responsibility {
    pub id: String,
    pub text: String,
    pub trigger: String,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub at_ms: u64,
    pub kind: String,
    pub summary: String,
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub id: String,
    pub name: String,
    pub digest: String,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Specialist {
    pub id: String,
    pub name: String,
    pub style: String,
    pub identity: Vec<Revision>,
    pub skills: Vec<String>,
    pub tools: Vec<String>,
    pub grants: Vec<String>,
    pub responsibilities: Vec<Responsibility>,
    pub activity: Vec<Activity>,
    pub artifacts: Vec<ArtifactRef>,
    pub namespace: String,
    pub paused: bool,
    pub revoked: bool,
    pub created_ms: u64,
}

impl Specialist {
    pub fn confirmed(&self) -> Option<&Revision> {
        self.identity
            .iter()
            .rev()
            .find(|revision| revision.confirmed_by.is_some())
    }

    pub fn view(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "style": self.style,
            "skills": self.skills,
            "tools": self.tools,
            "grants": self.grants,
            "namespace": self.namespace,
            "paused": self.paused,
            "revoked": self.revoked,
            "identity": self.identity.iter().map(|r| json!({
                "rev": r.rev,
                "digest": r.digest,
                "confirmed": r.confirmed_by.is_some(),
                "atMs": r.at_ms,
            })).collect::<Vec<_>>(),
            "responsibilities": self.responsibilities,
            "activity": self.activity,
            "artifacts": self.artifacts,
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    specialists: Vec<Specialist>,
}

static BOOK: Mutex<()> = Mutex::new(());

fn path() -> Result<PathBuf> {
    super::state_folder()
        .map(|dir| dir.join(FILE))
        .ok_or_else(|| Refusal::new("storage", format!("{} has no state folder", app_name())))
}

fn load(path: &std::path::Path) -> Result<Book> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| Refusal::new("storage", "the specialist book could not be read")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(_) => Err(Refusal::new(
            "storage",
            "the specialist book could not be read",
        )),
    }
}

fn write_failed<E>(_: E) -> Refusal {
    Refusal::new("storage", "the specialist book could not be written")
}

fn save(path: &std::path::Path, book: &Book) -> Result<()> {
    if let Some(parent) = path.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(write_failed)?;
    }
    let bytes = serde_json::to_vec(book).map_err(write_failed)?;
    rightkit_fs::atomic_write_private(path, &bytes).map_err(write_failed)
}

fn with_book<T>(change: impl FnOnce(&mut Book) -> Result<T>) -> Result<T> {
    let _guard = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let path = path()?;
    let mut book = load(&path)?;
    let out = change(&mut book)?;
    save(&path, &book)?;
    Ok(out)
}

fn read_book<T>(read: impl FnOnce(&Book) -> Result<T>) -> Result<T> {
    let _guard = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    read(&load(&path()?)?)
}

fn require_switch() -> Result<()> {
    if switch_on(SWITCH_SPECIALISTS) {
        Ok(())
    } else {
        Err(Refusal::new(
            "specialists_off",
            format!("specialists are switched off in {} settings", app_name()),
        ))
    }
}

fn new_id() -> Result<String> {
    let mut bytes = [0u8; 8];
    rightkit_crypto::random_fill(&mut bytes)
        .map_err(|_| Refusal::new("storage", "the system random source failed"))?;
    Ok(rightkit_fs::digest::hex(&bytes))
}

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(Refusal::new(
            "invalid_request",
            format!("a name is 1 to {MAX_NAME_CHARS} characters without control characters"),
        ));
    }
    Ok(name.to_string())
}

fn clean_identity(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_IDENTITY_BYTES {
        return Err(Refusal::new(
            "invalid_request",
            format!("an identity is 1 to {MAX_IDENTITY_BYTES} bytes"),
        ));
    }
    Ok(text.to_string())
}

fn first_revision(text: String) -> Revision {
    Revision {
        rev: 1,
        digest: digest_of(&[b"specialist.identity", text.as_bytes()]),
        text,
        at_ms: now_ms(),
        confirmed_by: None,
    }
}

fn find<'a>(book: &'a mut Book, id: &str) -> Result<&'a mut Specialist> {
    book.specialists
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| Refusal::new("unknown_specialist", "no specialist has that id"))
}

pub fn create(name: &str, identity: &str, style: &str, skills: Vec<String>) -> Result<Value> {
    require_switch()?;
    let name = clean_name(name)?;
    let text = clean_identity(identity)?;
    with_book(|book| {
        if book.specialists.iter().filter(|s| !s.revoked).count() >= MAX_SPECIALISTS {
            return Err(Refusal::new(
                "too_many_specialists",
                "revoke a specialist before creating another",
            ));
        }
        let id = new_id()?;
        let specialist = Specialist {
            namespace: format!("specialist-{id}"),
            id,
            name,
            style: style.chars().take(400).collect(),
            identity: vec![first_revision(text)],
            skills,
            tools: Vec::new(),
            grants: Vec::new(),
            responsibilities: Vec::new(),
            activity: Vec::new(),
            artifacts: Vec::new(),
            paused: false,
            revoked: false,
            created_ms: now_ms(),
        };
        let view = specialist.view();
        book.specialists.push(specialist);
        Ok(view)
    })
}

pub fn duplicate(id: &str, name: &str) -> Result<Value> {
    require_switch()?;
    let name = clean_name(name)?;
    with_book(|book| {
        let source = find(book, id)?.clone();
        if source.revoked {
            return Err(Refusal::new(
                "specialist_revoked",
                "a revoked specialist cannot be copied",
            ));
        }
        let text = source
            .confirmed()
            .map(|r| r.text.clone())
            .ok_or_else(|| Refusal::new("identity_unconfirmed", "no confirmed identity to copy"))?;
        if book.specialists.iter().filter(|s| !s.revoked).count() >= MAX_SPECIALISTS {
            return Err(Refusal::new(
                "too_many_specialists",
                "revoke a specialist before creating another",
            ));
        }
        let copy_id = new_id()?;
        let copy = Specialist {
            namespace: format!("specialist-{copy_id}"),
            id: copy_id,
            name,
            style: source.style,
            identity: vec![first_revision(text)],
            skills: source.skills,
            tools: Vec::new(),
            grants: Vec::new(),
            responsibilities: Vec::new(),
            activity: Vec::new(),
            artifacts: Vec::new(),
            paused: false,
            revoked: false,
            created_ms: now_ms(),
        };
        let view = copy.view();
        book.specialists.push(copy);
        Ok(view)
    })
}

pub fn propose_identity(id: &str, identity: &str) -> Result<Value> {
    require_switch()?;
    let text = clean_identity(identity)?;
    with_book(|book| {
        let specialist = find(book, id)?;
        if specialist.revoked {
            return Err(Refusal::new(
                "specialist_revoked",
                "a revoked specialist takes no change",
            ));
        }
        let rev = specialist.identity.last().map_or(1, |r| r.rev + 1);
        let digest = digest_of(&[b"specialist.identity", text.as_bytes()]);
        specialist.identity.push(Revision {
            rev,
            text,
            digest: digest.clone(),
            at_ms: now_ms(),
            confirmed_by: None,
        });
        Ok(json!({"id": id, "rev": rev, "digest": digest, "confirmed": false}))
    })
}

pub fn identity_action(id: &str, rev: u32, digest: &str) -> String {
    digest_of(&[
        b"specialist.confirm",
        id.as_bytes(),
        &rev.to_be_bytes(),
        digest.as_bytes(),
    ])
}

pub fn confirm_identity(id: &str, rev: u32, signed: &Value) -> Result<Value> {
    require_switch()?;
    let signed = approval_sig::Signed::from_value(signed)?;
    let shown = read_book(|book| {
        book.specialists
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.identity.iter().find(|r| r.rev == rev))
            .map(|r| r.digest.clone())
            .ok_or_else(|| Refusal::new("unknown_revision", "no such identity revision"))
    })?;
    let action = identity_action(id, rev, &shown);
    approval_sig::verify("specialist", id, &action, "", &signed)?;
    with_book(|book| {
        let specialist = find(book, id)?;
        if specialist.revoked {
            return Err(Refusal::new(
                "specialist_revoked",
                "a revoked specialist takes no change",
            ));
        }
        let revision = specialist
            .identity
            .iter_mut()
            .find(|r| r.rev == rev && r.digest == shown)
            .ok_or_else(|| {
                Refusal::new(
                    "identity_changed",
                    "the revision is not the one that was shown",
                )
            })?;
        revision.confirmed_by = Some(signed.key_id.clone());
        Ok(json!({"id": id, "rev": rev, "confirmed": true}))
    })
}

pub fn grant_action(id: &str, tools: &[String], grants: &[String]) -> String {
    let mut parts: Vec<&[u8]> = vec![b"specialist.grant", id.as_bytes()];
    for tool in tools {
        parts.push(tool.as_bytes());
    }
    parts.push(b"|");
    for grant in grants {
        parts.push(grant.as_bytes());
    }
    digest_of(&parts)
}

const KNOWN_GRANTS: [&str; 3] = ["health.read", "finance.read", "people.read"];

pub fn set_grants(
    id: &str,
    tools: Vec<String>,
    grants: Vec<String>,
    signed: &Value,
) -> Result<Value> {
    require_switch()?;
    if grants.iter().any(|g| !KNOWN_GRANTS.contains(&g.as_str())) {
        return Err(Refusal::new(
            "invalid_request",
            "an unknown grant was named",
        ));
    }
    if tools.len() > 64
        || tools.iter().any(|t| {
            !t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        })
    {
        return Err(Refusal::new("invalid_request", "a tool name is not valid"));
    }
    let signed = approval_sig::Signed::from_value(signed)?;
    approval_sig::verify(
        "specialist-grant",
        id,
        &grant_action(id, &tools, &grants),
        "",
        &signed,
    )?;
    with_book(|book| {
        let specialist = find(book, id)?;
        if specialist.revoked {
            return Err(Refusal::new(
                "specialist_revoked",
                "a revoked specialist takes no change",
            ));
        }
        specialist.tools = tools;
        specialist.grants = grants;
        Ok(specialist.view())
    })
}

pub fn set_paused(id: &str, paused: bool) -> Result<Value> {
    with_book(|book| {
        let specialist = find(book, id)?;
        if specialist.revoked {
            return Err(Refusal::new(
                "specialist_revoked",
                "the specialist is revoked",
            ));
        }
        specialist.paused = paused;
        Ok(json!({"id": id, "paused": paused}))
    })
}

pub fn revoke(id: &str) -> Result<Value> {
    with_book(|book| {
        let specialist = find(book, id)?;
        specialist.revoked = true;
        specialist.paused = true;
        specialist.tools.clear();
        specialist.grants.clear();
        specialist.responsibilities.clear();
        Ok(json!({
            "id": id,
            "revoked": true,
            "purgeNamespace": specialist.namespace,
        }))
    })
}

pub fn add_responsibility(id: &str, text: &str, trigger: &str) -> Result<Value> {
    require_switch()?;
    let text = text.trim();
    let trigger = trigger.trim();
    if text.is_empty() || text.chars().count() > 500 || trigger.is_empty() || trigger.len() > 120 {
        return Err(Refusal::new(
            "invalid_request",
            "a responsibility has text of 1 to 500 characters and a trigger",
        ));
    }
    with_book(|book| {
        let specialist = find(book, id)?;
        if specialist.revoked || specialist.responsibilities.len() >= 32 {
            return Err(Refusal::new(
                "specialist_unavailable",
                "this specialist takes no more responsibilities",
            ));
        }
        let rid = new_id()?;
        specialist.responsibilities.push(Responsibility {
            id: rid.clone(),
            text: text.to_string(),
            trigger: trigger.to_string(),
            state: "active".to_string(),
        });
        Ok(json!({"id": id, "responsibility": rid}))
    })
}

pub fn record_activity(id: &str, kind: &str, summary: &str, verified: bool) -> Result<()> {
    with_book(|book| {
        let specialist = find(book, id)?;
        specialist.activity.push(Activity {
            at_ms: now_ms(),
            kind: kind.chars().take(40).collect(),
            summary: summary.chars().take(300).collect(),
            verified,
        });
        let extra = specialist.activity.len().saturating_sub(MAX_ACTIVITY);
        specialist.activity.drain(..extra);
        Ok(())
    })
}

pub fn keep_artifact(id: &str, name: &str, digest: &str) -> Result<Value> {
    with_book(|book| {
        let specialist = find(book, id)?;
        if specialist.revoked || specialist.artifacts.len() >= MAX_ARTIFACTS {
            return Err(Refusal::new(
                "specialist_unavailable",
                "this specialist keeps no more artifacts",
            ));
        }
        let artifact = ArtifactRef {
            id: new_id()?,
            name: name.chars().take(120).collect(),
            digest: digest.chars().take(128).collect(),
            at_ms: now_ms(),
        };
        let view = json!({"id": id, "artifact": artifact.id});
        specialist.artifacts.push(artifact);
        Ok(view)
    })
}

pub fn list() -> Result<Value> {
    read_book(|book| {
        Ok(
            json!({"specialists": book.specialists.iter().map(Specialist::view).collect::<Vec<_>>()}),
        )
    })
}

pub struct Run {
    pub id: String,
    pub namespace: String,
    pub identity: String,
    pub tools: Vec<String>,
    pub grants: Vec<String>,
}

pub fn runnable(id: &str) -> Result<Run> {
    if !plain_id(id) {
        return Err(Refusal::new(
            "unknown_specialist",
            "no specialist has that id",
        ));
    }
    read_book(|book| {
        let specialist = book
            .specialists
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| Refusal::new("unknown_specialist", "no specialist has that id"))?;
        if specialist.revoked || specialist.paused {
            return Err(Refusal::new(
                "specialist_stopped",
                "the specialist is paused or revoked",
            ));
        }
        let identity = specialist.confirmed().ok_or_else(|| {
            Refusal::new(
                "identity_unconfirmed",
                "no identity revision has been confirmed on the owner's device",
            )
        })?;
        Ok(Run {
            id: specialist.id.clone(),
            namespace: specialist.namespace.clone(),
            identity: identity.text.clone(),
            tools: specialist.tools.clone(),
            grants: specialist.grants.clone(),
        })
    })
}

pub fn memory_scope(id: &str) -> Result<String> {
    runnable(id).map(|run| run.namespace)
}

pub fn may_read(id: &str, domain: Domain) -> Result<()> {
    let run = runnable(id)?;
    if run.grants.iter().any(|g| g == domain.grant()) {
        Ok(())
    } else {
        Err(Refusal::new(
            "no_grant",
            "this specialist does not hold the grant for that class of data",
        ))
    }
}

pub fn may_use_tool(id: &str, tool: &str) -> bool {
    runnable(id).is_ok_and(|run| run.tools.iter().any(|t| t == tool))
}

pub fn private_scope(scope: &str) -> bool {
    let scope = scope.to_ascii_lowercase();
    [
        "specialist-",
        "health",
        "finance",
        "person-",
        "household-",
        "dependent-",
    ]
    .iter()
    .any(|prefix| scope.starts_with(prefix))
}
