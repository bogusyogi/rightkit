//! What to offer after a sign-in in the browser: nothing, a new login, or a changed password, and the sites the owner
//! said never to ask about.
//!
//! ```text
//! popup.offer {origin, username, password}  -> {kind: "none" | "new" | "update", title, offer?, candidates?}
//! popup.keep  {origin, username, password, offer?, id?}
//!                                           -> {kind}        spends a click bound to the origin
//! popup.never {origin}                      -> {}
//! ```
//!
//! An update is decided here only where exactly one login of the origin has the captured user name. Where the user name
//! is missing, or several logins have it, `popup.offer` answers `new` with `offer` and `candidates`
//! (`{id, title, username}`, never a password), and the person picks one or saves a new login. `popup.keep` without
//! `id` then saves a new login, so an extension that does not read the candidates never changes a saved password
//! by a guess. With `id` it changes that login, only if `offer` named it for this origin and user name and it has not
//! changed since; otherwise it refuses with `not_offered` or `conflict`. Without `id` it decides again itself.
//!
//! The never list is a JSON array of origins in a private file ([`crate::assembly::VaultFiles::never_file`]). It holds
//! no secret and is not encrypted: it can be read on disk while the vault is locked. The window reads and shortens it
//! through [`crate::pairing`]; nothing a browser, an agent or the command line may call does either.
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rightkit_password_vault::engine::{JobResult, VaultHandle, AGENT_COLLECTION};
use rightkit_password_vault::{ItemKind, ItemSummary, Origin, Vault};
use serde_json::{json, Value};

use crate::pairing::PairingStore;
use crate::popup::PopupVault;
use crate::{invalid, lock, refuse, vault_error};

/// Held over each read and write of the never list: the pop-up adds to it while the window may be removing from it.
static NEVER_WRITES: Mutex<()> = Mutex::new(());

/// The most sites kept in the never list.
const MAX_NEVER: usize = 2000;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_USERNAME_CHARS: usize = 300;
/// The most logins one offer names.
const MAX_CANDIDATES: usize = 10;
/// The most offers remembered at once, and for how long. The extension holds a sign-in for two minutes.
const MAX_OFFERS: usize = 16;
const OFFER_TTL: Duration = Duration::from_secs(180);

/// What `popup.offer` named, so `popup.keep` changes nothing it did not. Ids and revisions only, no secret.
struct Offered {
    number: u64,
    origin: String,
    username: String,
    items: Vec<(String, u64)>,
    at: Instant,
}

/// The number of the last offer, and the offers still open.
static OFFERS: Mutex<(u64, Vec<Offered>)> = Mutex::new((0, Vec::new()));

fn remember(login: &Captured<'_>, candidates: &[Candidate]) -> u64 {
    let mut offers = lock(&OFFERS);
    offers.0 += 1;
    let number = offers.0;
    offers.1.retain(|one| one.at.elapsed() < OFFER_TTL);
    if offers.1.len() >= MAX_OFFERS {
        offers.1.remove(0);
    }
    offers.1.push(Offered {
        number,
        origin: login.origin.clone(),
        username: login.username.to_string(),
        items: candidates
            .iter()
            .map(|one| (one.id.clone(), one.revision))
            .collect(),
        at: Instant::now(),
    });
    number
}

/// The revision `id` had when offer `number` named it for this origin and user name.
fn offered(number: u64, login: &Captured<'_>, id: &str) -> Option<u64> {
    lock(&OFFERS)
        .1
        .iter()
        .find(|one| {
            one.number == number
                && one.at.elapsed() < OFFER_TTL
                && one.origin == login.origin
                && one.username == login.username
        })?
        .items
        .iter()
        .find(|(item, _)| item == id)
        .map(|(_, revision)| *revision)
}

fn forget(number: u64) {
    lock(&OFFERS).1.retain(|one| one.number != number);
}

/// A login the person may pick.
#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    id: String,
    revision: u64,
    title: String,
    username: String,
}

/// What the captured login would change.
#[derive(Debug, PartialEq, Eq)]
enum Offer {
    Nothing,
    New,
    Update {
        id: String,
        revision: u64,
        title: String,
    },
    /// The person says which login is meant, or saves a new one.
    Choose(Vec<Candidate>),
}

struct Captured<'a> {
    origin: String,
    username: &'a str,
    password: &'a str,
}

fn origin_of(params: &Value) -> JobResult<String> {
    params
        .get("origin")
        .and_then(Value::as_str)
        .and_then(|text| Origin::parse(text).ok())
        .map(|origin| origin.to_string())
        .ok_or_else(|| invalid("`origin` must be a page origin"))
}

fn captured(params: &Value) -> JobResult<Captured<'_>> {
    let text = |name: &str| {
        params
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(format!("`{name}` must be text")))
    };
    let (username, password) = (text("username")?, text("password")?);
    if password.is_empty()
        || password.len() > MAX_PASSWORD_BYTES
        || username.chars().count() > MAX_USERNAME_CHARS
    {
        return Err(invalid("that is not a login"));
    }
    Ok(Captured {
        origin: origin_of(params)?,
        username,
        password,
    })
}

fn never_list(store: &dyn PairingStore) -> JobResult<Vec<String>> {
    match store.load().map_err(|e| refuse("key_store", e))? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| refuse("key_store", "the never list cannot be read")),
        None => Ok(Vec::new()),
    }
}

fn keep_never_list(store: &dyn PairingStore, list: &[String]) -> JobResult<()> {
    let bytes = serde_json::to_vec(list)
        .map_err(|_| refuse("error", "the never list could not be written"))?;
    store.save(&bytes).map_err(|e| refuse("key_store", e))
}

/// Adds `origin` to the never list, dropping the oldest at the cap.
fn add_never(store: &dyn PairingStore, origin: String) -> JobResult<()> {
    let _writing = lock(&NEVER_WRITES);
    let mut list = never_list(store)?;
    if list.contains(&origin) {
        return Ok(());
    }
    if list.len() >= MAX_NEVER {
        list.remove(0);
    }
    list.push(origin);
    keep_never_list(store, &list)
}

/// Takes `origin` off the never list.
fn drop_never(store: &dyn PairingStore, origin: &str) -> JobResult<()> {
    let _writing = lock(&NEVER_WRITES);
    let mut list = never_list(store)?;
    let before = list.len();
    list.retain(|site| site != origin);
    if list.len() == before {
        return Ok(());
    }
    keep_never_list(store, &list)
}

/// The logins saved for `origin`. The agent collection is left out, as the window's commands leave it out.
fn logins_of(vault: &Vault, origin: &str) -> JobResult<Vec<ItemSummary>> {
    let hidden = vault
        .collection_names()
        .map_err(vault_error)?
        .into_iter()
        .find(|(_, name)| name == AGENT_COLLECTION)
        .map(|(id, _)| id);
    Ok(vault
        .matches_for(origin)
        .map_err(vault_error)?
        .into_iter()
        .filter(|item| {
            item.kind == ItemKind::Login && hidden.as_deref() != Some(item.collection.as_str())
        })
        .collect())
}

/// The logins saved for `login`'s origin, and what keeping it would change.
///
/// Read through the vault's handle, not the window's commands: a page can cause an offer by itself, and a command of
/// the window's would count as the owner being there and put off the idle lock.
fn compare(vault: &VaultHandle, login: &Captured<'_>) -> JobResult<Offer> {
    vault.access().with(|vault| {
        let mut meant = logins_of(vault, &login.origin)?;
        // A form with no user name could mean any login of the site.
        if !login.username.is_empty() {
            meant.retain(|item| item.username.as_deref() == Some(login.username));
        }
        if meant.is_empty() {
            return Ok(Offer::New);
        }
        let saved_already = meant.iter().any(|item| {
            vault
                .reveal(&item.id, "password")
                .is_ok_and(|saved| saved.expose() == login.password)
        });
        if saved_already {
            return Ok(Offer::Nothing);
        }
        if let ([item], false) = (meant.as_slice(), login.username.is_empty()) {
            return Ok(Offer::Update {
                id: item.id.clone(),
                revision: item.revision,
                title: item.title.clone(),
            });
        }
        let mut candidates: Vec<Candidate> = meant
            .into_iter()
            .map(|item| Candidate {
                id: item.id,
                revision: item.revision,
                title: item.title,
                username: item.username.unwrap_or_default(),
            })
            .collect();
        candidates
            .sort_by(|a, b| (&a.title, &a.username, &a.id).cmp(&(&b.title, &b.username, &b.id)));
        candidates.truncate(MAX_CANDIDATES);
        Ok(Offer::Choose(candidates))
    })
}

impl PopupVault {
    fn decide(&self, vault: &VaultHandle, login: &Captured<'_>) -> JobResult<Offer> {
        if never_list(self.never.as_ref())?.contains(&login.origin) {
            return Ok(Offer::Nothing);
        }
        compare(vault, login)
    }

    /// Where a new login goes: the account's default collection, or the first.
    fn new_item_collection(&self) -> JobResult<String> {
        let defaults = self.window("vault.defaults.get", json!({}))?;
        if let Some(id) = defaults.get("collection").and_then(Value::as_str) {
            return Ok(id.to_string());
        }
        self.window("vault.collections", json!({}))?
            .get("collections")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .and_then(|first| first.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| refuse("no_collection", "the vault has no place for a new login"))
    }

    pub(crate) fn offer(&self, vault: &VaultHandle, params: &Value) -> JobResult<Value> {
        let login = captured(params)?;
        Ok(match self.decide(vault, &login)? {
            Offer::Nothing => json!({ "kind": "none", "title": "" }),
            Offer::New => json!({ "kind": "new", "title": "" }),
            Offer::Update { title, .. } => json!({ "kind": "update", "title": title }),
            // `new` to an extension that does not read candidates: it offers, and saves, a new login.
            Offer::Choose(candidates) => {
                let number = remember(&login, &candidates);
                let listed: Vec<Value> = candidates
                    .iter()
                    .map(|c| json!({ "id": c.id, "title": c.title, "username": c.username }))
                    .collect();
                json!({ "kind": "new", "title": "", "offer": number, "candidates": listed })
            }
        })
    }

    /// Saves what the owner said yes to. An item is named only from an offer's candidates; otherwise the decision is
    /// made again here.
    pub(crate) fn keep(&self, vault: &VaultHandle, params: &Value) -> JobResult<Value> {
        let login = captured(params)?;
        match params.get("id") {
            None | Some(Value::Null) => {}
            Some(id) => {
                let id = id.as_str().ok_or_else(|| invalid("`id` must be text"))?;
                return self.keep_chosen(vault, &login, params, id);
            }
        }
        match self.decide(vault, &login)? {
            Offer::Nothing => Ok(json!({ "kind": "none" })),
            Offer::Update { id, revision, .. } => self.change_password(&id, revision, &login),
            Offer::New | Offer::Choose(_) => {
                let collection = self.new_item_collection()?;
                let host = login
                    .origin
                    .split_once("://")
                    .map_or(login.origin.as_str(), |(_, host)| host);
                self.window(
                    "vault.save",
                    json!({ "collection": collection, "kind": "login", "title": host,
                        "username": login.username, "origins": [login.origin],
                        "secrets": { "password": login.password } }),
                )?;
                Ok(json!({ "kind": "new" }))
            }
        }
    }

    /// The login the person picked among an offer's candidates.
    fn keep_chosen(
        &self,
        vault: &VaultHandle,
        login: &Captured<'_>,
        params: &Value,
        id: &str,
    ) -> JobResult<Value> {
        if never_list(self.never.as_ref())?.contains(&login.origin) {
            return Ok(json!({ "kind": "none" }));
        }
        let not_offered = || refuse("not_offered", "that login was not offered for this sign-in");
        let number = params
            .get("offer")
            .and_then(Value::as_u64)
            .ok_or_else(not_offered)?;
        let revision = offered(number, login, id).ok_or_else(not_offered)?;
        let unchanged = vault.access().with(|vault| {
            Ok(logins_of(vault, &login.origin)?
                .iter()
                .any(|item| item.id == id && item.revision == revision))
        })?;
        if !unchanged {
            return Err(refuse(
                "conflict",
                "that login changed since it was offered",
            ));
        }
        let kept = self.change_password(id, revision, login)?;
        forget(number);
        Ok(kept)
    }

    fn change_password(&self, id: &str, revision: u64, login: &Captured<'_>) -> JobResult<Value> {
        self.window(
            "vault.edit",
            json!({ "id": id, "expected_revision": revision,
                "set_secrets": { "password": login.password } }),
        )?;
        Ok(json!({ "kind": "update" }))
    }

    /// `popup.create`: a new login the person typed into the pop-up.
    pub(crate) fn create(&self, params: &Value) -> JobResult<Value> {
        let text = |name: &str| params.get(name).and_then(Value::as_str).unwrap_or_default();
        let title = text("title").trim();
        if title.is_empty() {
            return Err(invalid("a new login needs a title"));
        }
        let origins = match params.get("origins") {
            None | Some(Value::Null) => json!([]),
            Some(list) => list.clone(),
        };
        let password = text("password");
        let secrets = if password.is_empty() {
            json!({})
        } else {
            json!({ "password": password })
        };
        let collection = self.new_item_collection()?;
        let saved = self.window(
            "vault.save",
            json!({ "collection": collection, "kind": "login", "title": title,
                "username": text("username"), "origins": origins, "secrets": secrets }),
        )?;
        if let Some(id) = saved.get("id").and_then(Value::as_str) {
            self.used(id);
        }
        Ok(saved)
    }

    pub(crate) fn never(&self, params: &Value) -> JobResult<Value> {
        add_never(self.never.as_ref(), origin_of(params)?)?;
        Ok(json!({}))
    }

    /// `vault.browser.never_list`, for the window.
    pub(crate) fn never_sites(&self) -> JobResult<Value> {
        Ok(json!({ "origins": never_list(self.never.as_ref())? }))
    }

    /// `vault.browser.never_remove {origin}`, for the window: that site is offered again. A site not listed is no error.
    pub(crate) fn never_remove(&self, params: &Value) -> JobResult<Value> {
        drop_never(self.never.as_ref(), &origin_of(params)?)?;
        Ok(json!({}))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A list in memory. A read takes a while, so two writers that are not held apart read the same list.
    #[derive(Default)]
    struct Slow {
        kept: Mutex<Option<Vec<u8>>>,
        full: bool,
    }

    impl PairingStore for Slow {
        fn load(&self) -> Result<Option<Vec<u8>>, String> {
            let found = lock(&self.kept).clone();
            std::thread::sleep(Duration::from_millis(100));
            Ok(found)
        }

        fn save(&self, bytes: &[u8]) -> Result<(), String> {
            if self.full {
                return Err("the disk is full".to_string());
            }
            *lock(&self.kept) = Some(bytes.to_vec());
            Ok(())
        }
    }

    #[test]
    fn two_never_list_writes_at_once_both_stay() {
        let store = Slow::default();
        std::thread::scope(|scope| {
            for site in ["https://a.example", "https://b.example"] {
                let store = &store;
                scope.spawn(move || assert!(add_never(store, site.to_string()).is_ok()));
            }
        });
        let mut list = never_list(&store).unwrap_or_default();
        list.sort();
        assert_eq!(list, ["https://a.example", "https://b.example"]);
    }

    #[test]
    fn a_write_that_fails_is_reported_and_the_list_stays() {
        let store = Slow {
            kept: Mutex::new(Some(br#"["https://a.example"]"#.to_vec())),
            full: true,
        };
        for result in [
            drop_never(&store, "https://a.example"),
            add_never(&store, "https://b.example".to_string()),
        ] {
            assert_eq!(
                result.err().map(|e| e.code.to_string()),
                Some("key_store".to_string())
            );
        }
        assert_eq!(
            never_list(&store).unwrap_or_default(),
            ["https://a.example"]
        );
    }
}
