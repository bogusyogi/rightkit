//! People command surface: contacts, recipient autocomplete, contact groups.
//! Extracted from the commands monolith (M6). Since engine-split Move 8 every command forwards
//! to the `people.*` engine methods (`engine_api/people.rs`): the client credentials are in the
//! core's database and the refresh token in the credential store the core reads.

use tauri::State;

type Json = serde_json::Value;

async fn via_engine(
    engine: &State<'_, rightkit_mail_engine::engine::Engine>,
    method: &'static str,
    params: Json,
) -> Result<Json, String> {
    rightkit_mail_engine::engine::forward(engine, method, params).await
}

/// Resolve a sender email to a contact card (People API). ReadOnly, best-effort
/// (null when the address isn't in contacts).
#[tauri::command]
pub async fn lookup_contact(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    email: String,
) -> Result<Json, String> {
    via_engine(
        &engine,
        "people.lookup_contact",
        serde_json::json!({ "account_id": account_id, "email": email }),
    )
    .await
}

/// Search across personal contacts, Workspace directory, and "other contacts"
/// for compose recipient autocomplete (To/Cc/Bcc). ReadOnly, best-effort.
/// Returns up to 12 deduplicated Recipient candidates (contacts → directory →
/// other priority; deduped by lowercased email, first source wins).
/// An empty `query` returns an empty list — use `warm_people_cache` instead.
/// Local-first: the engine answers from the cached contacts when it can.
#[tauri::command]
pub async fn search_recipients(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    query: String,
) -> Result<Json, String> {
    via_engine(
        &engine,
        "people.search_recipients",
        serde_json::json!({ "account_id": account_id, "query": query }),
    )
    .await
}

/// Prime Google's server-side People cache. Call once when compose is focused
/// so the first real search returns results immediately (avoids the cold-cache
/// empty-result quirk). Best-effort: Google-side warm-up failures are logged and
/// swallowed; credential and engine errors are returned.
#[tauri::command]
pub async fn warm_people_cache(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<(), String> {
    via_engine(
        &engine,
        "people.warm_cache",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
    .map(|_| ())
}

/// Every personal contact (for export + duplicate detection). ReadOnly.
#[tauri::command]
pub async fn list_all_contacts(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<Json, String> {
    via_engine(
        &engine,
        "people.list_all_contacts",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Create a personal contact (import). Needs the writable contacts scope —
/// accounts that haven't re-consented get a clear 403. SafeMutation.
#[tauri::command]
pub async fn create_contact(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    name: String,
    emails: Vec<String>,
    phones: Vec<String>,
) -> Result<(), String> {
    via_engine(
        &engine,
        "people.create_contact",
        serde_json::json!({
            "account_id": account_id,
            "name": name,
            "emails": emails,
            "phones": phones,
        }),
    )
    .await
    .map(|_| ())
}

/// Update an existing contact. Requires its current etag.
/// SafeMutation.
#[tauri::command]
pub async fn update_contact(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    resource_name: String,
    etag: String,
    name: String,
    emails: Vec<String>,
    phones: Vec<String>,
) -> Result<(), String> {
    via_engine(
        &engine,
        "people.update_contact",
        serde_json::json!({
            "account_id": account_id,
            "resource_name": resource_name,
            "etag": etag,
            "name": name,
            "emails": emails,
            "phones": phones,
        }),
    )
    .await
    .map(|_| ())
}

/// Put duplicates into one contact, then delete them.
/// ReversibleMutation (Google keeps a 30-day undo).
#[tauri::command]
pub async fn merge_contacts(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    resource_name: String,
    duplicates: Vec<String>,
) -> Result<(), String> {
    via_engine(
        &engine,
        "people.merge_contacts",
        serde_json::json!({
            "account_id": account_id,
            "resource_name": resource_name,
            "duplicates": duplicates,
        }),
    )
    .await
    .map(|_| ())
}

/// Delete a personal contact.
/// ReversibleMutation (Google keeps a 30-day undo).
#[tauri::command]
pub async fn delete_contact(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    resource_name: String,
) -> Result<(), String> {
    via_engine(
        &engine,
        "people.delete_contact",
        serde_json::json!({ "account_id": account_id, "resource_name": resource_name }),
    )
    .await
    .map(|_| ())
}

/// The user's contact groups (labels) for recipient expansion. ReadOnly.
#[tauri::command]
pub async fn list_contact_groups(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<Json, String> {
    via_engine(
        &engine,
        "people.list_contact_groups",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Expand a contact group to its members' email addresses. ReadOnly.
#[tauri::command]
pub async fn expand_contact_group(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    resource_name: String,
) -> Result<Json, String> {
    via_engine(
        &engine,
        "people.expand_contact_group",
        serde_json::json!({ "account_id": account_id, "resource_name": resource_name }),
    )
    .await
}
