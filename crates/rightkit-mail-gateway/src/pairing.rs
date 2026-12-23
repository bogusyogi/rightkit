//! Pairing behind the Settings "Agents" section: the core's pairing
//! (`rightkit_agent_gateway::pairing`) at this adapter's [`Profile`] levels, in its words. v1
//! pairs one local engine; new agents are always read-only.

use super::outcome::Profile;
use super::registry;
use rightkit_agent_gateway::pairing as core;
use rightkit_db::rusqlite::Connection;

pub use core::{audit_page, AgentView, AuditView, KeyStore, DEFAULT_PAGE, MAX_PAGE};

pub fn list(conn: &Connection) -> Result<Vec<AgentView>, String> {
    core::list::<Profile>(conn)
}

/// Create a read-only agent for `accounts`, store its key, and revoke any earlier active agent.
/// An account the app does not have is refused before anything is created.
pub fn pair(
    conn: &Connection,
    keys: &dyn KeyStore,
    name: &str,
    accounts: &[String],
) -> Result<AgentView, String> {
    if accounts.is_empty() {
        return Err("Choose at least one account for the agent.".into());
    }
    for account in accounts {
        registry::require_account(conn, account)?;
    }
    core::pair::<Profile>(conn, keys, name, accounts)
}

/// Revoke at once; delete the stored key if the agent was the active one.
pub fn revoke_agent(conn: &Connection, keys: &dyn KeyStore, id: &str) -> Result<(), String> {
    core::revoke_agent::<Profile>(conn, keys, id)
}

/// Set an active agent's profile from Settings: `read_only`, `draft` or `send_with_approval`
/// (also with hyphens); anything else is refused.
pub fn set_profile(conn: &Connection, id: &str, profile: &str) -> Result<AgentView, String> {
    let profile = match profile {
        "read_only" | "read-only" => Profile::ReadOnly,
        "draft" => Profile::Draft,
        "send_with_approval" | "send-with-approval" => Profile::SendWithApproval,
        _ => return Err("Choose read-only, draft or send with approval.".into()),
    };
    core::set_profile(conn, id, profile)
}

#[cfg(test)]
mod account_tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Keys(RefCell<Option<String>>);

    impl KeyStore for Keys {
        fn store(&self, key: &str) -> Result<(), String> {
            *self.0.borrow_mut() = Some(key.to_string());
            Ok(())
        }
        fn delete(&self) -> Result<(), String> {
            *self.0.borrow_mut() = None;
            Ok(())
        }
    }

    fn store() -> Connection {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE accounts(id TEXT PRIMARY KEY);
             INSERT INTO accounts VALUES('me@example.com'), ('work@example.com');
             CREATE TABLE agents(id TEXT PRIMARY KEY, name TEXT NOT NULL, key_hash TEXT NOT NULL,
               created_at INTEGER NOT NULL, revoked_at INTEGER);",
        )
        .expect("schema");
        registry::migrate_to_grants(&conn).expect("grants");
        conn
    }

    fn own(accounts: &[&str]) -> Vec<String> {
        accounts.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn pairing_for_an_account_the_app_does_not_have_changes_nothing() {
        let (conn, keys) = (store(), Keys::default());
        let first = pair(&conn, &keys, "one", &own(&["me@example.com"])).expect("pair");
        let key = keys.0.borrow().clone();
        for accounts in [
            own(&["ghost@example.com"]),
            own(&["me@example.com", "ghost@example.com"]),
        ] {
            assert!(pair(&conn, &keys, "two", &accounts).is_err());
        }
        let agents = list(&conn).expect("list");
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, first.id);
        assert!(agents[0].revoked_at.is_none());
        assert_eq!(*keys.0.borrow(), key);
    }

    #[test]
    fn an_unknown_account_cannot_be_added_and_one_that_is_gone_does_not_block_a_removal() {
        let (conn, keys) = (store(), Keys::default());
        let both = own(&["me@example.com", "work@example.com"]);
        let agent = pair(&conn, &keys, "one", &both).expect("pair");
        let with_ghost = own(&["me@example.com", "ghost@example.com"]);
        assert!(registry::set_accounts(&conn, &agent.id, &with_ghost).is_err());
        let scopes = |conn: &Connection| {
            let mut s = registry::get_agent(conn, &agent.id)
                .expect("read")
                .expect("agent")
                .scopes;
            s.sort();
            s
        };
        assert_eq!(scopes(&conn), both);
        conn.execute("DELETE FROM accounts WHERE id = 'work@example.com'", [])
            .expect("delete");
        registry::set_accounts(&conn, &agent.id, &own(&["work@example.com"])).expect("removal");
        assert_eq!(scopes(&conn), own(&["work@example.com"]));
    }
}
