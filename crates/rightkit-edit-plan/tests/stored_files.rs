//! A ledger line and a plan intent as they lie in projects today must load and
//! verify: the entry hash covers the serialized struct, so a renamed or
//! reordered field would break every ledger already on disk.

use std::fs;

use rightkit_edit_plan::ledger::Ledger;
use rightkit_edit_plan::plan_intent::{list_intents, IntentStatus};
use rightkit_edit_plan::Profile;

const PROFILE: Profile = Profile {
    plan_schema: "cutright.edit-plan.v1",
    intent_schema: "cutright.plan-intent.v1",
    lock_label: "test ledger",
    rollback_reason: "rolled back",
    batch_reason: "one revision",
};

const LINE: &str = r#"{"schema_version":1,"seq":1,"id":"dec-000001","ts":"2026-10-06T01:00:00Z","project_id":"p1","kind":"cut","verdict":"accepted","subject":"plan:tighten:0:insert_clip","reason":"tighten the intro","note":null,"evidence":[{"kind":"edit_plan","reference":"tighten","blake3":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","note":"tighten the intro"}],"actor":{"kind":"agent","id":"legion"},"timeline_revision":"hhhh","format":null,"params":{},"client_request_id":"tighten#0","prev_hash":"0000000000000000000000000000000000000000000000000000000000000000","hash":"9c450f4a7dc2a9a2a85d3ebef716fe14092a1c6bf5ed067e8ec1d0ee20af8c5d"}"#;

const INTENT: &str = r#"{"schema":"cutright.plan-intent.v1","plan_id":"tighten","plan_hash":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","base_revision_hash":"gggg","expected_head_hash":"hhhh","ts":"2026-10-06T01:00:00Z","receipts":[{"kind":"cut","verdict":"accepted","subject":"plan:tighten:0:insert_clip","reason":"tighten the intro","note":null,"evidence":[{"kind":"edit_plan","reference":"tighten","blake3":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","note":"tighten the intro"}],"actor":{"kind":"agent","id":"legion"},"timeline_revision":"hhhh","format":null,"params":{},"client_request_id":"tighten#0"}],"status":"complete"}"#;

/// `blake3("tighten")`, the intent's file name.
const INTENT_NAME: &str = "b212a613547bf244302c2c4cc9da7b964ddc7c7d4489b6c56114597e7ff9140e.json";

#[test]
fn a_stored_ledger_and_intent_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let intents = dir.path().join("feedback/plan-intents");
    fs::create_dir_all(&intents).unwrap();
    fs::write(
        dir.path().join("feedback/ledger.v1.jsonl"),
        format!("{LINE}\n"),
    )
    .unwrap();
    fs::write(intents.join(INTENT_NAME), INTENT).unwrap();

    let ledger = Ledger::open(dir.path(), "p1", PROFILE.lock_label);
    let chain = ledger.verify().unwrap();
    assert!(chain.ok, "stored ledger must verify: {:?}", chain.broken_at);
    assert_eq!(ledger.replay().unwrap().len(), 1);

    let stored = list_intents(&PROFILE, dir.path()).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].status, IntentStatus::Complete);
}
