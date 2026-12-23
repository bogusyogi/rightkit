//! Which Google client a sign-in uses: the user's own pair from settings, else the built-in one.
//! Never half of each.

use super::creds::{resolve_creds_from_conn, CLIENT_ID_KEY, CLIENT_SECRET_KEY};
use crate::db;
use crate::test_support::open_db;

fn pair(id: &str, secret: &str) -> Option<(String, String)> {
    Some((id.to_string(), secret.to_string()))
}

#[test]
fn the_built_in_pair_is_used_only_without_a_complete_own_pair() {
    let (_dir, conn, _) = open_db();
    let resolve =
        || resolve_creds_from_conn(&conn, Some(" embedded-id "), Some(" embedded-secret "));
    let built_in = pair("embedded-id", "embedded-secret");

    assert_eq!(resolve(), built_in);
    assert_eq!(resolve_creds_from_conn(&conn, None, None), None);

    // An own id without its secret is not paired with the built-in secret.
    db::set_setting(&conn, CLIENT_ID_KEY, "db-id").unwrap();
    assert_eq!(resolve(), built_in);
    db::set_setting(&conn, CLIENT_SECRET_KEY, "").unwrap();
    assert_eq!(resolve(), built_in);

    db::set_setting(&conn, CLIENT_SECRET_KEY, "db-secret").unwrap();
    assert_eq!(resolve(), pair("db-id", "db-secret"));
}
