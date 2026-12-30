//! Offline proof for `rightkit-vault-wasm` 0.5.0, native build of the exported API. Every value is synthetic.
//! Each check prints `ok:` or `FAIL:`; any FAIL exits 1.

use std::process::ExitCode;

use rightkit_password_vault::KdfParams;
use rightkit_vault_wasm::{generate_password, kdf_capacity_kib, Core, CoreKeys, KeyCeremony};
use serde_json::{json, Value};
use zeroize::Zeroizing;

const PASSWORD: &str = "synthetic password for the proof only";
const SECRET: &str = "synthetic-secret-value-0001";

fn run() -> Result<Vec<(&'static str, bool)>, Box<dyn std::error::Error>> {
    let mut checks = Vec::new();
    checks.push((
        "64 MiB fits the build",
        kdf_capacity_kib() >= KdfParams::MIN_MEMORY_KIB,
    ));
    checks.push((
        "a password is generated",
        !generate_password("{}")?.is_empty(),
    ));

    let mut keys = CoreKeys::new(None);
    checks.push((
        "a weak master password is refused",
        keys.check_strength("password").is_err(),
    ));
    let created = keys.create_vault("acct_proof", PASSWORD)?;
    let made = keys.made.ok_or("no vault")?;
    let mut core = made.core;
    let collections: Value = serde_json::from_str(&core.collections()?)?;
    let draft = json!({
        "collection": collections.pointer("/0/id"), "kind": "login", "title": "Proof",
        "secrets": { "password": SECRET },
    });
    core.save(Zeroizing::new(draft.to_string()), 1.0)?;
    let stored = core.persisted_json()?;
    checks.push((
        "storage holds no plaintext",
        !stored.contains(SECRET) && !stored.contains("Proof"),
    ));
    let reopened = Core::open(&stored, Zeroizing::new(PASSWORD.into()))?;
    checks.push((
        "the stored vault reopens",
        reopened.list()?.contains("Proof"),
    ));
    let (recovered, _) = Core::recover(
        &stored,
        created.recovery_code,
        Zeroizing::new("violet anchor pudding 41".into()),
    )?;
    checks.push((
        "the recovery code sets a new password",
        recovered.list()?.contains("Proof"),
    ));
    Ok(checks)
}

fn main() -> ExitCode {
    match run() {
        Ok(checks) => {
            let mut failed = false;
            for (name, ok) in checks {
                println!("{}: {name}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            }
            if failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            println!("FAIL: {error}");
            ExitCode::FAILURE
        }
    }
}
