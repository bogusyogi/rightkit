//! Ledger recall held to one repository of a shared index.

use rightkit_context_runtime::ledger::{doc_spine, LedgerDb};

#[test]
fn another_repository_does_not_crowd_out_the_searched_one() {
    let home = tempfile::tempdir().unwrap();
    let db = LedgerDb::open(home.path().join("ledger.db")).unwrap();
    let crowd = tempfile::tempdir().unwrap();
    for index in 0..80 {
        std::fs::write(
            crowd.path().join(format!("doc{index}.md")),
            "# Needle\n\nneedle needle needle\n",
        )
        .unwrap();
    }
    let searched = tempfile::tempdir().unwrap();
    std::fs::write(
        searched.path().join("notes.md"),
        "# Notes\n\nA long paragraph about many other things that mentions the needle once.\n",
    )
    .unwrap();
    doc_spine::sync(&db, crowd.path()).unwrap();
    doc_spine::sync(&db, searched.path()).unwrap();
    let root = std::fs::canonicalize(searched.path())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");

    let hits = doc_spine::recall_in_root(&db, "needle", &root, 6).unwrap();

    assert!(!hits.is_empty());
    assert!(hits.iter().all(|hit| hit.source_ref.contains("notes.md")));
}
