//! Group 15, people (engine-split Move 8): contacts, recipient autocomplete and contact groups.
//! Each method moved from `commands/people.rs` (whose commands now only forward) with the same
//! guard class, audit action, validation and error text. The People API call runs through
//! `settings::block_on` on the blocking pool; client credentials come from the core's database
//! and the refresh token from `ctx.remote()`, so neither leaves the core.
//! UI-free.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::settings::{block_on, guard_and_creds, workspace_creds};
use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::safety::MutationClass::{ReversibleMutation, SafeMutation};

pub(crate) const LOOKUP_CONTACT: &str = "people.lookup_contact";
pub(crate) const SEARCH_RECIPIENTS: &str = "people.search_recipients";
pub(crate) const WARM_CACHE: &str = "people.warm_cache";
pub(crate) const LIST_ALL_CONTACTS: &str = "people.list_all_contacts";
pub(crate) const CREATE_CONTACT: &str = "people.create_contact";
pub(crate) const UPDATE_CONTACT: &str = "people.update_contact";
pub(crate) const MERGE_CONTACTS: &str = "people.merge_contacts";
pub(crate) const DELETE_CONTACT: &str = "people.delete_contact";
pub(crate) const LIST_CONTACT_GROUPS: &str = "people.list_contact_groups";
pub(crate) const EXPAND_CONTACT_GROUP: &str = "people.expand_contact_group";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 10] = [
        (LOOKUP_CONTACT, lookup_contact as Handler),
        (SEARCH_RECIPIENTS, search_recipients as Handler),
        (WARM_CACHE, warm_cache as Handler),
        (LIST_ALL_CONTACTS, list_all_contacts as Handler),
        (CREATE_CONTACT, create_contact as Handler),
        (UPDATE_CONTACT, update_contact as Handler),
        (MERGE_CONTACTS, merge_contacts as Handler),
        (DELETE_CONTACT, delete_contact as Handler),
        (LIST_CONTACT_GROUPS, list_contact_groups as Handler),
        (EXPAND_CONTACT_GROUP, expand_contact_group as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Deserialize)]
struct Acct {
    account_id: String,
}

#[derive(Deserialize)]
struct Lookup {
    account_id: String,
    email: String,
}

#[derive(Deserialize)]
struct Search {
    account_id: String,
    query: String,
}

#[derive(Deserialize)]
struct Create {
    account_id: String,
    name: String,
    emails: Vec<String>,
    phones: Vec<String>,
}

#[derive(Deserialize)]
struct Merge {
    account_id: String,
    resource_name: String,
    duplicates: Vec<String>,
}

#[derive(Deserialize)]
struct Update {
    account_id: String,
    resource_name: String,
    etag: String,
    name: String,
    emails: Vec<String>,
    phones: Vec<String>,
}

#[derive(Deserialize)]
struct Resource {
    account_id: String,
    resource_name: String,
}

/// Resolve a sender email to a contact card (People API). ReadOnly, best-effort (null when the
/// address isn't in contacts).
fn lookup_contact(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Lookup = parse(LOOKUP_CONTACT, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            block_on(crate::people::lookup_contact(
                &cid, &secret, &refresh, &p.email,
            ))
        }),
    )
}

/// Search across personal contacts, Workspace directory, and "other contacts" for compose
/// recipient autocomplete (To/Cc/Bcc). ReadOnly, best-effort. Returns up to 12 deduplicated
/// Recipient candidates. Local-first: the cached contacts answer offline and without a
/// per-keystroke network round-trip; only when the cache has no match for this account does it
/// fall back to the live People API.
fn search_recipients(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Search = parse(SEARCH_RECIPIENTS, params)?;
    finish(search(ctx, &p))
}

fn search(ctx: &EngineCtx, p: &Search) -> Result<Vec<crate::people::Recipient>, String> {
    let (local, have_cache) = ctx.read("search_recipients", |conn| {
        Ok((
            db::search_contacts_local(conn, &p.account_id, &p.query, 12)?,
            db::has_cached_contacts(conn, &p.account_id)?,
        ))
    })?;
    if !local.is_empty() {
        return Ok(local
            .into_iter()
            .map(|c| crate::people::Recipient {
                name: c.name,
                email: c.email,
                photo_url: c.photo_url,
            })
            .collect());
    }
    // Cache populated but no local hit, OR cache empty: try the network. If we're offline the
    // network call errors — when the cache exists we treat that as "no results" (don't surface
    // a network error for autocomplete); when there's no cache at all, propagate so the user
    // sees why it's empty.
    match workspace_creds(ctx, &p.account_id) {
        Ok((cid, secret, refresh)) => {
            match block_on(crate::people::search_recipients(
                &cid, &secret, &refresh, &p.query,
            )) {
                Ok(hits) => Ok(hits),
                Err(_) if have_cache => Ok(vec![]),
                Err(e) => Err(e),
            }
        }
        Err(_) if have_cache => Ok(vec![]),
        Err(e) => Err(e),
    }
}

/// Prime Google's server-side People cache. Call once when compose is focused so the first real
/// search returns results immediately. Best-effort.
fn warm_cache(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(WARM_CACHE, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            block_on(crate::people::warm_people_cache(&cid, &secret, &refresh))
        }),
    )
}

/// Every personal contact (for export + duplicate detection). ReadOnly.
fn list_all_contacts(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(LIST_ALL_CONTACTS, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            block_on(crate::people::list_all_contacts(&cid, &secret, &refresh))
        }),
    )
}

/// Create a personal contact (import). Needs the writable contacts scope — accounts that haven't
/// re-consented get a clear 403. SafeMutation.
fn create_contact(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Create = parse(CREATE_CONTACT, params)?;
    finish(create(ctx, &p))
}

/// A contact needs a name or an email. Checked before any guard, credential read or network call.
fn check_contact(name: &str, emails: &[String]) -> Result<(), String> {
    if name.trim().is_empty() && emails.is_empty() {
        return Err("a contact needs at least a name or an email".into());
    }
    Ok(())
}

fn create(ctx: &EngineCtx, p: &Create) -> Result<(), String> {
    check_contact(&p.name, &p.emails)?;
    let (cid, secret, refresh) =
        guard_and_creds(ctx, SafeMutation, "create_contact", &p.account_id)?;
    block_on(crate::people::create_contact(
        &cid,
        &secret,
        &refresh,
        p.name.trim(),
        &p.emails,
        &p.phones,
    ))
}

/// Update an existing contact. Requires its current etag. SafeMutation.
fn update_contact(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Update = parse(UPDATE_CONTACT, params)?;
    finish(
        guard_and_creds(ctx, SafeMutation, "update_contact", &p.account_id).and_then(
            |(cid, secret, refresh)| {
                block_on(crate::people::update_contact(
                    &cid,
                    &secret,
                    &refresh,
                    &p.resource_name,
                    &p.etag,
                    p.name.trim(),
                    &p.emails,
                    &p.phones,
                ))
            },
        ),
    )
}

/// Put duplicates into one contact, then delete them. ReversibleMutation (Google keeps a 30-day
/// undo).
fn merge_contacts(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Merge = parse(MERGE_CONTACTS, params)?;
    finish(
        guard_and_creds(ctx, ReversibleMutation, "merge_contacts", &p.account_id).and_then(
            |(cid, secret, refresh)| {
                block_on(crate::people::merge_contacts(
                    &cid,
                    &secret,
                    &refresh,
                    &p.resource_name,
                    &p.duplicates,
                ))
            },
        ),
    )
}

/// Delete a personal contact. ReversibleMutation (Google keeps a 30-day undo).
fn delete_contact(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Resource = parse(DELETE_CONTACT, params)?;
    finish(
        guard_and_creds(ctx, ReversibleMutation, "delete_contact", &p.account_id).and_then(
            |(cid, secret, refresh)| {
                block_on(crate::people::delete_contact(
                    &cid,
                    &secret,
                    &refresh,
                    &p.resource_name,
                ))
            },
        ),
    )
}

/// The user's contact groups (labels) for recipient expansion. ReadOnly.
fn list_contact_groups(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Acct = parse(LIST_CONTACT_GROUPS, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            block_on(crate::people::list_contact_groups(&cid, &secret, &refresh))
        }),
    )
}

/// Expand a contact group to its members' email addresses. ReadOnly.
fn expand_contact_group(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: Resource = parse(EXPAND_CONTACT_GROUP, params)?;
    finish(
        workspace_creds(ctx, &p.account_id).and_then(|(cid, secret, refresh)| {
            block_on(crate::people::expand_contact_group(
                &cid,
                &secret,
                &refresh,
                &p.resource_name,
            ))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_contact_is_refused_before_anything_else() {
        assert_eq!(
            check_contact("   ", &[]).unwrap_err(),
            "a contact needs at least a name or an email"
        );
        assert!(check_contact("Ada", &[]).is_ok());
        assert!(check_contact("", &["ada@example.com".to_string()]).is_ok());
    }
}
