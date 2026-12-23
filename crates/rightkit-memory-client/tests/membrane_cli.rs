//! How the client reads the `membrane` CLI: exit codes, document schemas, a binary that cannot
//! start and one that never answers.

use rightkit_memory_client::membrane::*;

#[test]
fn exit_codes_map_to_errors() {
    assert!(matches!(
        map_exit(Some(1), "membrane: boom"),
        MembraneError::Internal(reason) if reason == "boom"
    ));
    assert!(matches!(map_exit(Some(2), "x"), MembraneError::Usage(_)));
    assert!(matches!(
        map_exit(Some(3), "membrane: repository is not enrolled"),
        MembraneError::NotAvailable(reason) if reason == "repository is not enrolled"
    ));
    assert!(matches!(
        map_exit(Some(4), "membrane: no resident"),
        MembraneError::ResidentUnreachable(_)
    ));
    assert!(matches!(
        map_exit(Some(9), "x"),
        MembraneError::Exit { code: Some(9), .. }
    ));
}

#[test]
fn unknown_schema_major_is_rejected() {
    let accepted = ["membrane.status"];
    assert!(parse_document(r#"{"schema":"membrane.status.v1"}"#, &accepted).is_ok());
    assert!(matches!(
        parse_document(r#"{"schema":"membrane.status.v2"}"#, &accepted),
        Err(MembraneError::UnsupportedSchema { .. })
    ));
    assert!(matches!(
        parse_document(r#"{"schema":"membrane.where.v1"}"#, &accepted),
        Err(MembraneError::Parse(_))
    ));
    assert!(matches!(
        parse_document("not json", &accepted),
        Err(MembraneError::Parse(_))
    ));
}

#[test]
fn a_binary_that_cannot_start_is_a_spawn_error() {
    let dir = tempfile::tempdir().unwrap();
    let cli = MembraneCli::new(dir.path().join("nope.exe"));
    assert!(matches!(cli.run(&[]), Err(MembraneError::Spawn(_))));
}

#[cfg(unix)]
#[test]
fn timeout_kills_the_child() {
    use std::time::{Duration, Instant};

    let cli = MembraneCli::new("/bin/sleep".into()).with_timeout(Duration::from_millis(300));
    let started = Instant::now();
    let error = cli.run(&["30".to_string()]).unwrap_err();
    assert!(matches!(error, MembraneError::Timeout(_)), "{error:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "kill must return promptly"
    );
}
