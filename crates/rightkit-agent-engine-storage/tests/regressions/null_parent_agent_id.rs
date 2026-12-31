//! Guards that a NULL `parent_agent_id` reads as a root binding (bogusyogi/rightkit#2588).

use rightkit_agent_engine_storage::{DriverBindingRow, Storage};

fn binding(id: &str) -> DriverBindingRow {
    DriverBindingRow {
        id: id.into(),
        driver_kind: "codex".into(),
        session_id: format!("session-{id}"),
        vendor_session_id: None,
        vendor_thread_id: None,
        vendor_turn_id: None,
        binary_version: "1.2.3".into(),
        schema_hash: "sha256:schema".into(),
        status: "running".into(),
        last_event_key: None,
        last_event_cursor: None,
        host_agent_id: None,
        parent_agent_id: String::new(),
        provider_id: None,
        transport_kind: None,
        account_profile_id: None,
        auth_mode: None,
        account_fingerprint: None,
        model_id: None,
        executable_path: None,
        executable_sha256: None,
        protocol_version: None,
        profile_hash: None,
        policy_hash: None,
        tool_schema_hash: None,
        harness_attestation_id: None,
        isolation_mode: None,
        resume_strategy: None,
        context_epoch: 0,
        process_generation: 0,
        created_at: "2026-07-22T00:00:00Z".into(),
        updated_at: "2026-07-22T00:00:00Z".into(),
    }
}

#[test]
fn null_parent_agent_id_reads_as_root_binding() {
    let store = Storage::open_in_memory().unwrap();
    store.upsert_driver_binding(&binding("old")).unwrap();
    store.upsert_driver_binding(&binding("new")).unwrap();
    let changed = store
        .conn()
        .execute(
            "UPDATE driver_bindings SET parent_agent_id=NULL WHERE id='old'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);

    let active = store.list_active_driver_bindings();
    assert!(
        active.is_ok(),
        "active bindings must load: {:?}",
        active.err()
    );
    let active = active.unwrap();
    assert_eq!(active.len(), 2);
    assert!(active.iter().all(|row| row.parent_agent_id.is_empty()));

    let old = store.get_driver_binding("old").unwrap().unwrap();
    assert_eq!(old.parent_agent_id, "");
}
