use rightkit_evidence_governance::receipt_store::ReceiptStore;
use serde_json::json;

#[test]
fn a_receipt_that_cannot_be_written_is_an_error_and_the_chain_goes_on_after_it() {
    let root = std::env::temp_dir().join(format!("rk-receipts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = ReceiptStore::new(&root).unwrap();
    assert_eq!(store.try_append(&json!({"n": 1})).unwrap()["sequence"], 1);
    let file = root.join("receipts.jsonl");
    let kept = root.join("kept.jsonl");
    std::fs::rename(&file, &kept).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(store.try_append(&json!({"n": 2})).is_err());
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&kept, &file).unwrap();
    assert_eq!(store.try_append(&json!({"n": 3})).unwrap()["sequence"], 2);
    assert_eq!(store.verify_chain()["ok"], true);
    let _ = std::fs::remove_dir_all(&root);
}
