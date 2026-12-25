//! Push refusals against an installation that belongs to this test alone. A push mints the
//! session's caller from the installation registry and checks an owner key against the state
//! root, so both folders are moved off the host account. This is its own test binary, with one
//! test, because the environment is process-wide.
use rightkit_context_runtime::authorization::{
    default_registry_path, MEMORY_CALLER, MEMORY_SCOPE_SWITCH,
};
use rightkit_context_runtime::paths::host_env_name;
use rightkit_context_runtime::{cli, memory_provenance, MemDb, MemoryStore};
use serde_json::json;

#[test]
fn push_refuses_secret_material_and_a_wrong_owner_key() {
    // Under the target folder, not the system temp folder: inside a `ClaudeProfiles` shell the
    // temp folder is in the profile, and the registry lookup maps such a path back to the account.
    std::fs::create_dir_all(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path().join("home");
    let roaming = home.join("AppData").join("Roaming");
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    std::env::set_var("APPDATA", &roaming);
    std::env::set_var("LOCALAPPDATA", home.join("AppData").join("Local"));
    std::env::remove_var("XDG_DATA_HOME");
    std::env::remove_var("XDG_CACHE_HOME");
    std::env::remove_var("XDG_CONFIG_HOME");
    // The session's own caller settings: unset, the push runs as the owner with scope enforced.
    std::env::remove_var(host_env_name(MEMORY_CALLER));
    std::env::remove_var(host_env_name(MEMORY_SCOPE_SWITCH));
    // Both checked before anything is read or written there.
    assert_eq!(
        default_registry_path(),
        Some(roaming.join("Cortex").join("project-registry.json"))
    );
    let key_path = memory_provenance::key_path();
    assert!(key_path.starts_with(&home), "{}", key_path.display());
    // With a key on file, the wrong key below is refused by comparison, not for want of a key.
    memory_provenance::ensure_key().unwrap();

    let store = MemoryStore::try_open_with_embedder(
        MemDb::open(dir.path().join("cortex.db")).unwrap(),
        std::sync::Arc::new(rightkit_memory_core::HashEmbedder::new()),
    )
    .unwrap();
    let secret = format!("deploy key is AKIA{}", "ABCDEFGHIJKLMNOP");
    let error = cli::push_memory_into(&store, &json!({"content": secret})).unwrap_err();
    assert!(error.starts_with("memory_secret_refused"), "{error}");
    let error = cli::push_memory_into(
        &store,
        &json!({"content": "the build runs on Fridays", "ownerKey": "0".repeat(64)}),
    )
    .unwrap_err();
    assert!(error.starts_with("owner_key_invalid"), "{error}");
}
