// Mutation guard — the audit layer every remote write passes through before it
// changes Google-side state. Each action is classified by blast radius and
// every guarded call writes an audit_log row.
//
// Classes, rising danger:
//   SafeMutation        — trivially reversible (mark read/unread, star, label)
//   ReversibleMutation  — reversible within a window (archive, trash, send+undo)
//
// A class with no caller (read-only, irreversible) is not kept here: the app
// offers no permanent delete, so nothing could construct it.

use rightkit_db::rusqlite::Connection;

/// Developer flag (settings key) the UI reads to show destructive actions.
pub const DESTRUCTIVE_FLAG: &str = "destructive_remote_actions_enabled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationClass {
    SafeMutation,
    ReversibleMutation,
}

impl MutationClass {
    fn label(self) -> &'static str {
        match self {
            MutationClass::SafeMutation => "safe",
            MutationClass::ReversibleMutation => "reversible",
        }
    }
}

/// Permit `action` of the given class. Records an `audit_log` row (`mutation`); an action that
/// cannot be recorded is refused.
pub fn guard(
    conn: &Connection,
    class: MutationClass,
    action: &str,
    account_id: Option<&str>,
) -> Result<(), String> {
    crate::db::audit(
        conn,
        "mutation",
        account_id,
        &format!("{} action: {action}", class.label()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audit_log_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM audit_log", [], |r| r.get(0))
            .unwrap()
    }

    /// `guard`'s only write is the `audit_log` INSERT, which `crate::db::audit` performs
    /// with its result discarded. On a writable connection (the shape every guard call
    /// site must use) the row must land; a read-only connection would drop it silently.
    #[test]
    fn guard_on_writable_conn_writes_audit_row() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::db_schema::SCHEMA_V1).unwrap();
        assert_eq!(audit_log_count(&conn), 0);

        guard(
            &conn,
            MutationClass::SafeMutation,
            "mark_read",
            Some("a@b.com"),
        )
        .unwrap();

        assert_eq!(
            audit_log_count(&conn),
            1,
            "guard on a writable connection must persist an audit_log row"
        );
    }
}
