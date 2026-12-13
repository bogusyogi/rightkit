//! Registry consumer for rightkit-context 0.1.0: builds against the published API only.
//! It does not start the resident or touch any store.
use rightkit_context::{
    protocol, runtime, EXIT_OK, EXIT_RESIDENT_UNREACHABLE, SCHEMA_CONTEXT_PULL,
    SCHEMA_MEMORY_SEARCH,
};

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

#[cfg(windows)]
fn rebind_isolation() -> Result<(), String> {
    use rightkit_context::native_init::{init, InitOptions};
    use std::fs;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("clock: {e}"))?
        .as_nanos();
    let temp = std::env::temp_dir().join(format!(
        "rightkit-context-consumer-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir(&temp).map_err(|e| format!("create fixture exclusively: {e}"))?;
    let outcome = rebind_isolation_in(&temp, init, |root| InitOptions {
        root,
        repository_id: "repo-qa".into(),
        scope_id: "scope-qa".into(),
        rebind_from: None,
        virtual_id: None,
        tenant_id: None,
        parents: Vec::new(),
        native: None,
        config: None,
        dry_run: false,
    });
    let _ = fs::remove_dir_all(&temp);
    outcome
}

#[cfg(windows)]
fn rebind_isolation_in(
    temp: &std::path::Path,
    init: fn(&rightkit_context::native_init::InitOptions) -> Result<serde_json::Value, String>,
    options: impl Fn(std::path::PathBuf) -> rightkit_context::native_init::InitOptions,
) -> Result<(), String> {
    use std::fs;

    let profile_appdata = temp
        .join("ClaudeProfiles")
        .join("qa")
        .join("AppData")
        .join("Roaming");
    let account_registry = temp
        .join("AppData")
        .join("Roaming")
        .join("Cortex")
        .join("project-registry.json");
    let profile_registry = profile_appdata.join("Cortex").join("project-registry.json");
    let old_root = temp.join("old-root");
    let new_root = temp.join("new-root");
    fs::create_dir_all(&old_root).map_err(|e| format!("create old root: {e}"))?;
    fs::create_dir_all(&new_root).map_err(|e| format!("create new root: {e}"))?;

    std::env::set_var("APPDATA", &profile_appdata);
    std::env::set_var("USERPROFILE", temp);
    std::env::set_var("HOME", temp);
    std::env::remove_var("RIGHTKIT_CONTEXT_PROJECT_REGISTRY");

    let registry = serde_json::json!({
        "schema_version": 2,
        "bindings": {
            old_root.to_string_lossy().into_owned(): {
                "repository_id": "repo-qa",
                "scope_id": "scope-qa",
                "scope_descriptor": {"kind": "filesystem", "path": "scope-qa"},
                "grant_policy": {"level": "write-proposed"}
            }
        }
    });
    let bytes = serde_json::to_vec_pretty(&registry).map_err(|e| format!("serialize: {e}"))?;
    for path in [&account_registry, &profile_registry] {
        fs::create_dir_all(path.parent().ok_or("registry has no parent")?)
            .map_err(|e| format!("create registry directory: {e}"))?;
        fs::write(path, &bytes).map_err(|e| format!("seed registry: {e}"))?;
    }

    let resolved = rightkit_context_runtime::authorization::default_registry_path()
        .ok_or("account registry path is unresolvable")?;
    if resolved != account_registry {
        return Err(format!(
            "account registry resolved to {} not {}",
            resolved.display(),
            account_registry.display()
        ));
    }

    let original = |what: &str| -> Result<(), String> {
        let loaded = rightkit_context_runtime::authorization::load_installation_registry()
            .map_err(|denial| format!("{what}: registry does not load: {}", denial.detail()))?;
        match loaded.bindings() {
            [binding]
                if binding.repository_id == "repo-qa"
                    && binding.root == old_root.to_string_lossy() =>
            {
                Ok(())
            }
            other => Err(format!(
                "{what}: expected the original binding, got {} binding(s)",
                other.len()
            )),
        }
    };
    original("before the rebind")?;
    let mut rebind = options(new_root);
    rebind.rebind_from = Some(old_root.clone());
    match init(&rebind) {
        Ok(receipt) => return Err(format!("rebind was not refused: {receipt}")),
        Err(detail) if !detail.contains("profile_registry_orphaned") => {
            return Err(format!("rebind refused for another reason: {detail}"))
        }
        Err(_) => {}
    }
    for (path, what) in [
        (&account_registry, "account"),
        (&profile_registry, "profile"),
    ] {
        let after = fs::read(path).map_err(|e| format!("reread {what} registry: {e}"))?;
        if after != bytes {
            return Err(format!(
                "{what} registry bytes changed after the refused rebind"
            ));
        }
    }
    original("after the refused rebind")
}

fn main() {
    #[cfg(windows)]
    check(
        rebind_isolation().map_err(|e| eprintln!("{e}")).is_ok(),
        "a profile-orphaning rebind is refused and leaves the account registry untouched",
    );
    check(
        EXIT_OK == 0 && EXIT_RESIDENT_UNREACHABLE != EXIT_OK,
        "exit codes are distinct",
    );
    check(
        SCHEMA_CONTEXT_PULL.ends_with(".v1") && SCHEMA_MEMORY_SEARCH.ends_with(".v1"),
        "output schema ids are versioned",
    );
    check(
        !protocol::SHAPES.is_empty(),
        "the protocol re-export carries the contract shapes",
    );
    check(
        runtime::digest::digest_str("x").starts_with("sha256:"),
        "the runtime re-export is usable",
    );
    println!("rightkit-context consumer: all checks passed");
}
