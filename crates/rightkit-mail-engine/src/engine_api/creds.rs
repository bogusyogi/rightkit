//! Google client credential resolution shared by the shell commands and the
//! engine handlers. UI-free: the connection comes from the caller.

use crate::db;

pub(crate) const CLIENT_ID_KEY: &str = "google_client_id";

pub(crate) const CLIENT_SECRET_KEY: &str = "google_client_secret";

pub(crate) fn embedded_client_id() -> Option<&'static str> {
    crate::host::host()
        .google
        .id
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

pub(crate) fn embedded_client_secret() -> Option<&'static str> {
    crate::host::host()
        .google
        .secret
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

pub(crate) fn read_creds_from_conn(
    conn: &rightkit_db::rusqlite::Connection,
) -> Option<(String, String)> {
    resolve_creds_from_conn(conn, embedded_client_id(), embedded_client_secret())
}

pub(crate) fn resolve_creds_from_conn(
    conn: &rightkit_db::rusqlite::Connection,
    embedded_id: Option<&str>,
    embedded_secret: Option<&str>,
) -> Option<(String, String)> {
    let id = db::get_setting(conn, CLIENT_ID_KEY).ok().flatten();
    let secret = db::get_setting(conn, CLIENT_SECRET_KEY).ok().flatten();
    resolve_creds(id, secret, embedded_id, embedded_secret)
}

/// Client id, secret and the account's refresh token for the agent's Gmail calls (draft, send,
/// trash), read through the gated reader and the OS credential store. UI-free: this is what
/// the core process runs, and it refuses while the app is locked.
pub(crate) fn workspace_creds_for_state(
    state: &crate::AppState,
    account_id: &str,
) -> Result<(String, String, String), String> {
    let (cid, secret) =
        crate::db_gate::with_reader_gated(state, "agent_creds", |c| Ok(read_creds_from_conn(c)))
            .unwrap_or(None)
            .ok_or("no Google credentials configured")?;
    let refresh =
        crate::credential_store::read_named(&crate::credential_store::oauth_name(account_id))
            .ok_or("no stored refresh token for account")?;
    Ok((cid, secret, refresh))
}

/// Read Google client creds through the settings repository without reaching
/// for `state.inner.lock()`. Same precedence as `read_creds_from_conn`.
pub(crate) fn read_creds_from_repos(
    repos: &crate::runtime::repos::SqliteRepos,
) -> Option<(String, String)> {
    let id = repos.settings.setting_get(CLIENT_ID_KEY).ok().flatten();
    let secret = repos.settings.setting_get(CLIENT_SECRET_KEY).ok().flatten();
    resolve_creds(id, secret, embedded_client_id(), embedded_client_secret())
}

/// Shared precedence logic: a non-empty (id, secret) pair from the DB wins;
/// otherwise fall back to the embedded build-time constants. Both
/// `resolve_creds_from_conn` (writer/reader `Connection` path) and
/// `read_creds_from_repos` (repos path) delegate here so the two call paths
/// are provably identical instead of two hand-maintained copies of the same
/// match — see `command_tests::read_creds_from_repos_matches_read_creds_from_conn`.
pub(crate) fn resolve_creds(
    db_id: Option<String>,
    db_secret: Option<String>,
    embedded_id: Option<&str>,
    embedded_secret: Option<&str>,
) -> Option<(String, String)> {
    let id = db_id.filter(|v| !v.is_empty());
    let secret = db_secret.filter(|v| !v.is_empty());
    match (id, secret) {
        (Some(i), Some(s)) => Some((i, s)),
        _ => {
            let id = embedded_id.map(str::trim).filter(|v| !v.is_empty());
            let secret = embedded_secret.map(str::trim).filter(|v| !v.is_empty());
            match (id, secret) {
                (Some(i), Some(s)) => Some((i.to_string(), s.to_string())),
                _ => None,
            }
        }
    }
}
