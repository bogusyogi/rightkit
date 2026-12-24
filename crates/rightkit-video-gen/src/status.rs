//! Finding the installed engine, its readiness report and its model catalog. No generation, no
//! spend.

use std::path::PathBuf;

use rightkit_engine_host::apps::{discover_installed, AppEntry};
use rightkit_media_gen_client::{GenerationClient, ProcessRunner};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::host::Host;

/// The installed engine: `user_path` when it names a file, else discovery of the installed app
/// `engine_id` among `apps`. Fails as `<engine_id>_not_installed` with `not_installed`, or as
/// `<engine_id>_unavailable` with `no_engine` when the app is there without an engine.
pub fn locate_engine(
    user_path: Option<&str>,
    apps: &[AppEntry],
    engine_id: &str,
    not_installed: &str,
    no_engine: &str,
) -> Result<PathBuf> {
    if let Some(path) = user_path.filter(|s| !s.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
    }
    let found = discover_installed(apps)
        .into_iter()
        .find(|l| l.app == engine_id);
    match found {
        Some(l) => match l.engine_path {
            Some(path) => Ok(PathBuf::from(path)),
            None if l.installed => Err(Error::new(&format!("{engine_id}_unavailable"), no_engine)),
            None => Err(Error::new(
                &format!("{engine_id}_not_installed"),
                not_installed,
            )),
        },
        None => Err(Error::new(
            &format!("{engine_id}_not_installed"),
            not_installed,
        )),
    }
}

/// Discovery plus the engine's contract gate, as `{installed, ready, action, error, ..}`.
/// `action` is `install` or `update`.
pub fn status(host: &Host<'_>, dry_run: bool) -> Value {
    let id = host.engine_id;
    let engine = match (host.engine)() {
        Ok(path) => path,
        Err(e) => {
            let code = e.code(id);
            let action = if code == format!("{id}_not_installed") {
                "install"
            } else {
                "update"
            };
            return json!({"installed": false, "ready": false, "action": action,
                "error": {"code": code, "message": e.to_string()}});
        }
    };
    if dry_run {
        return json!({"dry_run": true, "installed": true, "engine_path": engine, "ready": null});
    }
    let client = GenerationClient::new(ProcessRunner::new(&engine));
    match client.check_capabilities() {
        Ok(info) => json!({
            "installed": true, "ready": true, "action": null, "engine_path": engine,
            "app_version": info.app_version, "contract_version": info.contract_version,
            "error": null,
        }),
        Err(e) => {
            let code = e.wire_code(id);
            let action = if code == format!("{id}_outdated") {
                "update"
            } else {
                "install"
            };
            json!({"installed": true, "ready": false, "action": action, "engine_path": engine,
                "error": {"code": code, "message": e.to_string()}})
        }
    }
}

/// The installed engine's model catalog as flat rows.
pub fn models(host: &Host<'_>, dry_run: bool) -> Result<Value> {
    let engine = (host.engine)()?;
    if dry_run {
        return Ok(json!({"dry_run": true, "engine_path": engine}));
    }
    let client = GenerationClient::new(ProcessRunner::new(&engine));
    Ok(client.catalog()?.rows())
}
