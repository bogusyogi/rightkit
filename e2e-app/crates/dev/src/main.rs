//! Unpublished dev entry. The QA host owns admission, snapshot, guard and restore.
use rightkit_credentials::{Config, Namespace, Store};
use rightkit_qa_host::{app_data, QaApp};
use rightkit_tauri_shell::{single_instance_host, SingleInstanceGuard};
use std::path::{Path, PathBuf};

struct Fixture;
const BUNDLE: &str = "app.rightsuite.rke2e";

fn app_dir() -> PathBuf {
    let roots = rightkit_daemon::mode::roots(&rke2e_protocol::APP, rke2e_protocol::init())
        .expect("resolve RkE2E data roots");
    roots.app_dir
}

impl QaApp for Fixture {
    const NAME: &'static str = "RkE2E";
    const LIVE_PROGRAM: &'static str = "rke2e";
    const DEV_PROGRAM: &'static str = "rke2e-dev";
    const HELPERS: &'static [&'static str] = &["rke2e-engine"];
    type Instance = SingleInstanceGuard;

    fn use_production_data() {
        rke2e_protocol::init();
    }
    fn data_roots() -> Vec<PathBuf> {
        vec![
            app_dir(),
            app_data::webview_root(BUNDLE).expect("resolve RkE2E webview root"),
        ]
    }
    fn recovery_folder() -> PathBuf {
        let dir = app_dir();
        let name = dir
            .file_name()
            .expect("RkE2E data folder has a name")
            .to_string_lossy();
        dir.with_file_name(format!("{name}.qa-recovery"))
    }
    fn data_key() -> Result<String, String> {
        Ok(String::new())
    }
    fn newest_work(root: &Path) -> Option<i64> {
        // Preserve session data when an existing tree cannot be inspected.
        fn newest(path: &Path) -> Result<Option<i64>, std::io::Error> {
            let entries = match std::fs::read_dir(path) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            };
            let mut latest = None;
            for entry in entries {
                let entry = entry?;
                let meta = std::fs::symlink_metadata(entry.path())?;
                if meta.file_type().is_symlink() {
                    return Err(std::io::Error::other("unexpected link in app data"));
                }
                let time = meta
                    .modified()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(std::io::Error::other)?
                    .as_millis()
                    .min(i64::MAX as u128) as i64;
                latest = Some(latest.map_or(time, |old: i64| old.max(time)));
                if meta.is_dir() {
                    if let Some(child) = newest(&entry.path())? {
                        latest = Some(latest.unwrap_or(child).max(child));
                    }
                }
            }
            Ok(latest)
        }
        newest(root).unwrap_or(Some(i64::MAX)).or(Some(0))
    }
    fn ready() -> Result<(), String> {
        for root in Self::data_roots() {
            match std::fs::read_dir(&root) {
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(format!("cannot inspect {}: {e}", root.display())),
            }
        }
        Ok(())
    }
    fn hold_single_instance() -> Result<Self::Instance, String> {
        single_instance_host::hold("rke2e", "RkE2E is already running")
    }
}

// The engine and dev entry are Gate outputs in the same directory. Refuse
// another executable even if a caller supplies a different environment value.
fn verified_engine() -> PathBuf {
    let dev = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .expect("resolve the RkE2E dev entry");
    let engine = std::env::var_os("RKE2E_ENGINE_BIN")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .and_then(|path| path.canonicalize().ok())
        .expect("RKE2E_ENGINE_BIN must name the verified engine");
    let name = format!("rke2e-engine{}", std::env::consts::EXE_SUFFIX);
    assert!(
        engine.is_file()
            && engine.parent() == dev.parent()
            && engine.file_name().is_some_and(|file| file == name.as_str()),
        "RkE2E engine must be beside the dev entry"
    );
    engine
}

fn main() {
    // The shell acquires the same instance after the snapshot. No second hold is needed.
    rightkit_qa_host::run_session::<Fixture, _>(
        || Ok(()),
        |session| {
            // The fixture produces no audio. right-ctl passes the engine
            // verified by the external journey; never fall back to PATH.
            let engine = verified_engine();
            rke2e::run_with(
                Some(engine),
                session.hidden,
                || {
                    let namespace =
                        Namespace::new("app.rightsuite.rke2e.qa").map_err(|e| e.to_string())?;
                    Ok(Store::open(Config::new(namespace).read_only()))
                },
                |builder| builder.plugin(rightkit_qa_host::builder::<tauri::Wry>("rke2e").build()),
            );
        },
    );
}
