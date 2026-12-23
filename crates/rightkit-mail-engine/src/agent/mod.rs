//! Agent surface: the gate, pairing registry, audit log and read handlers live in
//! `rightkit-mail-gateway`; this module re-exports them under the paths the app's engine and
//! shell use, implements the gateway's host seam ([`host_impl`]), the Gmail halves of the
//! creators and mailers (`*_gmail`) and serves the gate over the rightkit-daemon transport
//! (`service`).
//!
//! Nothing an agent can call sends, forwards or deletes mail. An agent's `send`, `forward` and
//! `delete` only create a pending approval; the user's click in the app window acts
//! (`approval::approve`, the one code that can build `approval::Approved`, which `send_gmail`
//! needs, and, through `approval_trash::finish_delete`, the one that can build
//! `approval_trash::ApprovedTrash`, which `trash_gmail` needs).
pub(crate) use rightkit_mail_gateway::{
    access, approval, approval_trash, attach_path, attachment, draft, draft_view, export, forward,
    gate, import_file, mutate, outcome, pairing, registry,
};

use rightkit_db::rusqlite::Connection;

/// Move agent levels and accounts into their grants. Run on the writer after every open that
/// applied the mail schema, before the connection serves a call; safe to repeat. A failure is
/// logged and does not fail the open, so mail stays usable.
pub(crate) fn migrate_grants(conn: &Connection) {
    if let Err(e) = registry::migrate_to_grants(conn) {
        crate::write_perf_diag(&format!("agent grant migration failed: {e}"));
    }
}

/// Take `account_id` out of every agent's grant. A grant scope does not cascade on account
/// deletion, and a leftover one would apply again if the account were reconnected.
pub(crate) fn drop_account_from_grants(conn: &Connection, account_id: &str) -> Result<(), String> {
    for agent in registry::list_agents(conn)? {
        if agent.scopes.iter().any(|a| a == account_id) {
            let kept: Vec<String> = agent
                .scopes
                .into_iter()
                .filter(|a| a != account_id)
                .collect();
            registry::set_accounts(conn, &agent.id, &kept)?;
        }
    }
    Ok(())
}

pub(crate) mod attachment_gmail;
pub(crate) mod draft_gmail;
pub(crate) mod forward_gmail;
mod gmail_accounts;
pub(crate) mod host_impl;
pub(crate) mod mutate_gmail;
pub(crate) mod send_gmail;
pub(crate) mod service;
pub(crate) mod trash_gmail;

#[cfg(test)]
mod agent_path_tests;
#[cfg(test)]
mod gmail_adapter_tests;
