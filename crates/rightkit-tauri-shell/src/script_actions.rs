//! An allowlisted, audited action command: the host manages [`ScriptActionAllowlist`] with its own
//! action names; `execute_script_action` refuses every other name and appends each accepted one to
//! `<app cache>/script-actions/audit.jsonl`.

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

/// The action names the host accepts.
pub struct ScriptActionAllowlist(pub &'static [&'static str]);

impl ScriptActionAllowlist {
    fn check(&self, action: &str) -> Result<(), String> {
        if self.0.contains(&action) {
            Ok(())
        } else {
            Err(format!("action not allowlisted: {action}"))
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptActionResult {
    action: String,
    accepted: bool,
    audit_path: String,
}

#[tauri::command]
pub fn execute_script_action(
    app: AppHandle,
    allowlist: State<'_, ScriptActionAllowlist>,
    action: String,
) -> Result<ScriptActionResult, String> {
    allowlist.check(&action)?;
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("script-actions");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let audit = dir.join("audit.jsonl");
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".to_string());
    let entry = serde_json::json!({ "action": action, "at": ts, "result": "accepted" });
    if let Err(error) = rightkit_fs::append_record(
        &audit,
        format!("{entry}\n").as_bytes(),
        rightkit_fs::AppendOptions::default().durable(false),
    ) {
        eprintln!("[desktop] append_record failed and was ignored: {error:?}");
    }
    Ok(ScriptActionResult {
        action,
        accepted: true,
        audit_path: audit.to_string_lossy().into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::ScriptActionAllowlist;

    #[test]
    fn only_listed_actions_pass() {
        let allow = ScriptActionAllowlist(&["open-about"]);
        assert_eq!(allow.check("open-about"), Ok(()));
        assert_eq!(
            allow.check("rm"),
            Err("action not allowlisted: rm".to_string())
        );
        assert!(allow.check("open-about ").is_err());
    }
}
