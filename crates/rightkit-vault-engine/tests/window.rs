//! The window's modules over a real vault file, with synthetic data.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, JobError, JobResult, SecretKeyStore, Sink, VaultAccess,
    VaultCommands,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_engine::health::HealthHost;
use rightkit_vault_engine::import::ImportHost;
use rightkit_vault_engine::{commands, hook};
use rightkit_vault_health::{BreachChecker, BreachError, RangeEntry, PREFIX_LEN};
use serde_json::{json, Value};
use zeroize::Zeroizing;

type R<T = ()> = Result<T, String>;

const PASSWORD: &str = "synthetic master password";
const SECRET: &str = "SYNTHETIC_CANARY_123";

#[derive(Default)]
struct MemKeys(Mutex<Option<Zeroizing<Vec<u8>>>>);

impl SecretKeyStore for MemKeys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Zeroizing::new(key.to_vec()));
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

/// Answers one padding entry with a count of zero, and keeps what it was asked.
#[derive(Clone, Default)]
struct Spy(Arc<Mutex<Vec<String>>>);

impl BreachChecker for Spy {
    fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
        let mut asked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push(prefix.to_string());
        Ok(vec![RangeEntry {
            suffix: "0".repeat(40 - PREFIX_LEN),
            count: 0,
        }])
    }
}

struct App {
    folder: PathBuf,
    /// What a broker built from the vault's own commands would offer.
    vault: Arc<dyn CommandSet>,
    window: Arc<dyn CommandSet>,
    spy: Spy,
    changes: Arc<AtomicUsize>,
}

impl App {
    fn open(tag: &str) -> R<App> {
        let folder =
            std::env::temp_dir().join(format!("vault-engine-{tag}-{}", std::process::id()));
        let data = folder.join("data");
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(folder.join("out")).map_err(|e| e.to_string())?;
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = changes.clone();
        let changed = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let import = ImportHost::new(&data, "Example Vault", changed);
        let spy = Spy::default();
        let health = Arc::new(HealthHost::with_checker(Box::new(spy.clone())));
        let kdf = KdfParams {
            memory_kib: 19 * 1024,
            iterations: 2,
            lanes: 1,
        };
        let keys = Box::new(MemKeys::default());
        let agents = hook(health.clone(), hook(import.clone(), Arc::new(NoAgents)));
        let vault: Arc<dyn CommandSet> =
            Arc::new(VaultCommands::new(data.join("vault.rkpv"), kdf, keys).with_agent(agents));
        let app = App {
            window: commands(health, commands(import, vault.clone())),
            folder,
            vault,
            spy,
            changes,
        };
        app.run("vault.create", json!({ "password": PASSWORD }))?;
        Ok(app)
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, JobError> {
        let sink: Sink = Arc::new(|_| {});
        self.window.call(method, &params, false, &sink)
    }

    fn run(&self, method: &str, params: Value) -> R<Value> {
        self.call(method, params)
            .map_err(|e| format!("{method}: {} {}", e.code, e.message))
    }

    fn refused(&self, method: &str, params: Value) -> String {
        self.call(method, params)
            .map_or_else(|e| e.code, |answer| format!("accepted: {answer}"))
    }

    fn out(&self, name: &str) -> PathBuf {
        self.folder.join("out").join(name)
    }

    fn titles(&self) -> R<usize> {
        let list = self.run("vault.list", json!({}))?;
        Ok(list["items"].as_array().map_or(0, Vec::len))
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Best effort: a folder left in the temporary directory holds made-up data only.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn csv(path: &Path) -> R {
    let rows = format!(
        "Title,URL,Username,Password,Notes,OTPAuth\nOne,https://one.example,me,{SECRET},,\nTwo,https://two.example,me,{SECRET},,\n"
    );
    std::fs::write(path, rows).map_err(|e| e.to_string())
}

#[test]
fn the_modules_are_the_windows_alone_and_a_dry_run_does_nothing() -> R {
    let app = App::open("window")?;
    let own = |method: &String| {
        method.starts_with("vault.import.")
            || method.starts_with("vault.export.")
            || method.starts_with("vault.health.")
    };
    assert_eq!(app.window.methods().iter().filter(|m| own(m)).count(), 7);
    assert!(!app.vault.methods().iter().any(own));
    let sink: Sink = Arc::new(|_| {});
    let params = json!({ "path": app.out("dry.csv"), "kind": "csv", "confirm": true });
    app.window
        .call("vault.export.open", &params, true, &sink)
        .map_err(|e| e.message)?;
    assert!(!app.out("dry.csv").exists());
    Ok(())
}

#[test]
fn an_import_shows_no_secret_waits_for_the_vault_and_can_be_run_again() -> R {
    let app = App::open("import")?;
    csv(&app.out("logins.csv"))?;
    let from = json!({ "format": "apple_csv", "path": app.out("logins.csv") });
    let preview = app.run("vault.import.preview", from.clone())?;
    assert!(!preview.to_string().contains(SECRET), "{preview}");
    assert_eq!(app.titles()?, 0);

    app.run("vault.lock", json!({}))?;
    assert_eq!(app.refused("vault.import.commit", from.clone()), "locked");
    app.run("vault.unlock", json!({ "password": PASSWORD }))?;
    let done = app.run("vault.import.commit", from.clone())?;
    assert_eq!(done["saved"], 2, "{done}");
    assert_eq!(app.changes.load(Ordering::SeqCst), 1);
    let again = app.run("vault.import.commit", from)?;
    assert_eq!(
        (&again["saved"], &again["skipped_present"]),
        (&json!(0), &json!(2))
    );
    assert_eq!(app.changes.load(Ordering::SeqCst), 1);
    assert_eq!(app.titles()?, 2);
    Ok(())
}

#[test]
fn an_export_stays_out_of_the_apps_data_and_replaces_nothing_unasked() -> R {
    let app = App::open("export")?;
    csv(&app.out("logins.csv"))?;
    let from = json!({ "format": "apple_csv", "path": app.out("logins.csv") });
    app.run("vault.import.commit", from)?;

    let sealed = |path: PathBuf| json!({ "path": path, "passphrase": "a made up export phrase" });
    let inside = app.folder.join("data").join("export");
    assert_eq!(
        app.refused("vault.export.sealed", sealed(inside)),
        "invalid"
    );
    let around = app
        .folder
        .join("out")
        .join("..")
        .join("data")
        .join("export");
    assert_eq!(
        app.refused("vault.export.sealed", sealed(around)),
        "invalid"
    );
    app.run("vault.export.sealed", sealed(app.out("vault.export")))?;
    assert_eq!(
        app.refused("vault.export.sealed", sealed(app.out("vault.export"))),
        "exists"
    );
    let bytes = std::fs::read(app.out("vault.export")).map_err(|e| e.to_string())?;
    assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));

    let open =
        |confirm: Value| json!({ "path": app.out("open.csv"), "kind": "csv", "confirm": confirm });
    assert_eq!(
        app.refused("vault.export.open", open(json!(false))),
        "confirmation_required"
    );
    assert_eq!(
        app.refused("vault.export.open", open(json!("true"))),
        "invalid"
    );
    assert!(!app.out("open.csv").exists());
    app.run("vault.export.open", open(json!(true)))?;
    let text = std::fs::read_to_string(app.out("open.csv")).map_err(|e| e.to_string())?;
    assert!(text.contains(SECRET));
    Ok(())
}

#[test]
fn health_tells_no_password_and_asks_out_only_after_a_yes() -> R {
    let app = App::open("health")?;
    csv(&app.out("logins.csv"))?;
    let from = json!({ "format": "apple_csv", "path": app.out("logins.csv") });
    app.run("vault.import.commit", from)?;

    let report = app.run("vault.health.report", json!({}))?;
    assert!(!report.to_string().contains(SECRET));
    assert_eq!(report["summary"]["reused_items"], 2, "{report}");
    assert!(report["summary"]["breached"].is_null());
    assert!(report["items"][0]["advice"].is_array() || report["items"][0]["advice"].is_object());

    let check = "vault.health.breach_check";
    assert_eq!(app.refused(check, json!({})), "confirmation_required");
    assert_eq!(app.refused(check, json!({ "confirm": "true" })), "invalid");
    let asked = || {
        app.spy
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    };
    assert!(asked().is_empty());
    // A padding entry with a count of zero is not a breach, and only a prefix left.
    let checked = app.run(check, json!({ "confirm": true }))?;
    assert_eq!(checked["summary"]["breached"], 0);
    assert!(!asked().is_empty());
    assert!(asked().iter().all(|prefix| prefix.len() == PREFIX_LEN));
    let folder = json!({ "confirm": true, "folders": ["relative"] });
    assert_eq!(app.refused("vault.health.dev_files", folder), "invalid");
    Ok(())
}
