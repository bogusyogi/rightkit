use super::*;

fn workspace() -> tempfile::TempDir {
    tempfile::TempDir::new().unwrap()
}

/// EFF-006: a journal left at `prepared` must never be read as proof that
/// zero mutations executed. Recovery inspects the real filesystem and
/// reports which journaled paths actually changed.
#[test]
fn prepared_journal_with_committed_mutations_is_reported_as_partial() {
    let dir = workspace();
    let root = dir.path();
    let applied = root.join("applied.txt");
    let untouched = root.join("untouched.txt");
    std::fs::write(&applied, "before\n").unwrap();
    std::fs::write(&untouched, "before\n").unwrap();

    // Pre-images as they were when the batch was prepared.
    let applied_revision = revision(&applied).unwrap();
    let untouched_revision = revision(&untouched).unwrap();

    // Hand-write the durable journal exactly as `persist_batch_journal`
    // leaves it: phase `prepared`, no receipt, because the process died
    // before settlement.
    let journal_dir = root.join(".rightkit").join("mutation-journal");
    std::fs::create_dir_all(&journal_dir).unwrap();
    let payload = json!({
        "schema": 1,
        "journalId": "batch-1",
        "phase": "prepared",
        "intents": [
            {
                "index": 0,
                "intent": MutationIntent::replace(&applied, applied_revision),
                "payloadBytes": 5,
            },
            {
                "index": 1,
                "intent": MutationIntent::replace(&untouched, untouched_revision),
                "payloadBytes": 5,
            }
        ],
        "receipt": Value::Null,
    });
    std::fs::write(
        journal_dir.join("batch-1.json"),
        serde_json::to_vec_pretty(&payload).unwrap(),
    )
    .unwrap();

    // The crash happened AFTER the first mutation committed.
    std::fs::write(&applied, "after\n").unwrap();

    let reconciliations = recover_mutation_journals(root).unwrap();
    assert_eq!(reconciliations.len(), 1);
    let report = &reconciliations[0];
    assert_eq!(report.journal_id, "batch-1");
    assert_eq!(report.phase, "prepared");

    // The decisive assertion: `prepared` did NOT mean nothing happened.
    assert!(
        report.observed_partial_application(),
        "recovery must surface that the batch was partially applied"
    );
    assert_eq!(
        report.entries[0].state,
        JournalEntryState::ChangedSincePrepare,
        "the committed mutation must be reported as changed"
    );
    assert_eq!(
        report.entries[1].state,
        JournalEntryState::NotApplied,
        "the uncommitted mutation must be reported as not applied"
    );
}

/// A prepared batch where the process died before ANY commit reports every
/// entry as not applied - so the honest signal is not just "always partial".
#[test]
fn prepared_journal_with_no_commits_reports_nothing_applied() {
    let dir = workspace();
    let root = dir.path();
    let first = root.join("a.txt");
    let second = root.join("b.txt");
    std::fs::write(&first, "before\n").unwrap();
    std::fs::write(&second, "before\n").unwrap();

    let journal_dir = root.join(".rightkit").join("mutation-journal");
    std::fs::create_dir_all(&journal_dir).unwrap();
    let payload = json!({
        "schema": 1,
        "journalId": "batch-2",
        "phase": "prepared",
        "intents": [
            {"index": 0, "intent": MutationIntent::replace(&first, revision(&first).unwrap())},
            {"index": 1, "intent": MutationIntent::replace(&second, revision(&second).unwrap())},
        ],
        "receipt": Value::Null,
    });
    std::fs::write(
        journal_dir.join("batch-2.json"),
        serde_json::to_vec_pretty(&payload).unwrap(),
    )
    .unwrap();

    let report = &recover_mutation_journals(root).unwrap()[0];
    assert!(!report.observed_partial_application());
    assert!(report
        .entries
        .iter()
        .all(|entry| entry.state == JournalEntryState::NotApplied));
}

/// Settled journals are not reconciled - they already carry an exact receipt.
#[test]
fn settled_journals_are_not_reconstructed_from_the_filesystem() {
    let dir = workspace();
    let root = dir.path();
    let journal_dir = root.join(".rightkit").join("mutation-journal");
    std::fs::create_dir_all(&journal_dir).unwrap();
    for (id, phase) in [("batch-c", "complete"), ("batch-p", "partial")] {
        std::fs::write(
            journal_dir.join(format!("{id}.json")),
            serde_json::to_vec_pretty(&json!({
                "schema": 1,
                "journalId": id,
                "phase": phase,
                "intents": [],
                "receipt": Value::Null,
            }))
            .unwrap(),
        )
        .unwrap();
    }
    assert!(recover_mutation_journals(root).unwrap().is_empty());
}

/// Path locks nobody holds any more are dropped, so the table does not grow per path touched.
#[test]
fn dropped_path_locks_leave_the_table() {
    let dir = workspace();
    let service = FileService::default();
    for n in 0..1_000 {
        let lock = service
            .path_lock(&dir.path().join(format!("lock-{n}.txt")))
            .unwrap();
        drop(lock);
    }
    let live = canonical_path_locks().lock().unwrap().len();
    assert!(live < 500, "{live} path locks kept");
}

/// A settled batch keeps no journal file, so the journal directory does not grow per batch.
#[test]
fn settled_batches_leave_no_journal_file_behind() {
    let dir = workspace();
    let root = dir.path();
    let service = FileService::default();
    for n in 0..50 {
        let path = root.join(format!("batch-{n}.txt"));
        let receipt = service
            .write_batch_with_receipts(
                root,
                vec![MutationBatchEntry::Write {
                    intent: MutationIntent::create(&path),
                    bytes: b"x".to_vec(),
                }],
            )
            .map_err(|failure| failure.to_string())
            .unwrap();
        assert!(receipt.complete);
    }
    let journal_dir = root.join(".rightkit").join("mutation-journal");
    let left = std::fs::read_dir(&journal_dir)
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(left, 0);
}

/// A workspace that never ran a batch has nothing to reconcile.
#[test]
fn absent_journal_directory_is_not_an_error() {
    let dir = workspace();
    assert!(recover_mutation_journals(dir.path()).unwrap().is_empty());
}
