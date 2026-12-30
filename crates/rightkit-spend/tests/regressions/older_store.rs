//! A budget store from an older build is refused by name, never read with its missing column.
#![cfg(feature = "project-budgets")]

use rightkit_db::rusqlite;
use rightkit_spend::project_budgets::{ProjectBudgets, Store};

const CONFIG: ProjectBudgets = ProjectBudgets {
    actor: "host",
    route: "host.budget",
    seal_service: "host.budget-seal",
    seal_account: "budget-seal-v1",
    seal_domain: b"host.budget.seal.v1",
    approval_tool: "budget.approve",
    product: "Host",
    command: "host budget",
};

#[test]
fn an_older_store_with_budgets_is_refused_by_name_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("budgets.sqlite3");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE budgets(id TEXT); INSERT INTO budgets VALUES('kept');
             CREATE TABLE allowances(id TEXT); PRAGMA user_version = 1;",
        )
        .unwrap();
    match Store::open_at(&path, CONFIG) {
        Err(error) => assert_eq!(error.code, "store_unsupported"),
        Ok(_) => panic!("a store without the reservation column was opened"),
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    let kept: String = conn
        .query_row("SELECT id FROM budgets", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, "kept");
}
