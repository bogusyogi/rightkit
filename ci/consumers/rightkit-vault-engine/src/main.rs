// rightkit-vault-engine 0.1.0 consumed by exact registry pin, outside the workspace.
// State: one folder in the temporary directory with made-up data, removed at the end.
use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, JobError, JobResult, SecretKeyStore, Sink, VaultAccess,
    VaultCommands,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_engine::health::HealthHost;
use rightkit_vault_engine::import::ImportHost;
use rightkit_vault_engine::{commands, hook};
use serde_json::{json, Value};
use zeroize::Zeroizing;

const SECRET: &str = "SYNTHETIC_CANARY_123";

#[derive(Default)]
struct MemKeys(Mutex<Option<Zeroizing<Vec<u8>>>>);

impl SecretKeyStore for MemKeys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(self.0.lock().expect("lock").clone())
    }
    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().expect("lock") = Some(Zeroizing::new(key.to_vec()));
        Ok(())
    }
}

struct NoAgents;

impl AgentHook for NoAgents {
    fn call(&self, _: &Caller<'_>, _: &str, _: &Value, _: &VaultAccess<'_>) -> JobResult<Value> {
        Err(JobError::new("unsupported", "no agents here"))
    }
    fn on_lock(&self) {}
}

fn main() {
    let folder = std::env::temp_dir().join(format!("vault-engine-consumer-{}", std::process::id()));
    let data = folder.join("data");
    std::fs::create_dir_all(&data).expect("folder");
    let import = ImportHost::new(&data, "Example Vault", Arc::new(|| {}));
    let health = HealthHost::new();
    let kdf = KdfParams {
        memory_kib: 19 * 1024,
        iterations: 2,
        lanes: 1,
    };
    let agents = hook(health.clone(), hook(import.clone(), Arc::new(NoAgents)));
    let vault: Arc<dyn CommandSet> = Arc::new(
        VaultCommands::new(data.join("vault.rkpv"), kdf, Box::new(MemKeys::default()))
            .with_agent(agents),
    );
    let window = commands(health, commands(import, vault.clone()));
    let added = |set: &Arc<dyn CommandSet>| {
        let methods = set.methods();
        methods.iter().filter(|m| m.starts_with("vault.import.")).count()
    };
    assert_eq!((added(&window), added(&vault)), (2, 0));

    let sink: Sink = Arc::new(|_| {});
    let call = |method: &str, params: Value| {
        window
            .call(method, &params, false, &sink)
            .map_err(|e| e.code)
    };
    call("vault.create", json!({ "password": "synthetic master password" })).expect("created");
    let file = folder.join("logins.csv");
    let rows = format!(
        "Title,URL,Username,Password,Notes,OTPAuth\nOne,https://one.example,me,{SECRET},,\nTwo,https://two.example,me,{SECRET},,\n"
    );
    std::fs::write(&file, rows).expect("a file to import");
    let from = json!({ "format": "apple_csv", "path": file });
    let preview = call("vault.import.preview", from.clone()).expect("preview");
    assert!(!preview.to_string().contains(SECRET));
    let done = call("vault.import.commit", from).expect("commit");
    assert_eq!(done["saved"], 2);
    let report = call("vault.health.report", json!({})).expect("report");
    assert_eq!(report["summary"]["reused_items"], 2);
    assert!(!report.to_string().contains(SECRET));
    let open = json!({ "path": folder.join("open.csv"), "kind": "csv" });
    assert_eq!(call("vault.export.open", open).err().as_deref(), Some("confirmation_required"));
    std::fs::remove_dir_all(&folder).expect("cleaned");
    println!("rightkit-vault-engine registry consumer: ok");
}
