//! Safe Antigravity hook registration in `~/.gemini/config/hooks.json`.

use super::{Change, Harness};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const PRODUCT: &str = "antigravity";

pub const EVENTS: [&str; 3] = ["SessionStart", "PreInvocation", "Stop"];

pub fn path() -> PathBuf {
    crate::chat::account_home()
        .join(".gemini")
        .join("config")
        .join("hooks.json")
}

pub fn command() -> Result<String, String> {
    let cli = super::super::envelope::cli();
    if !Path::new(cli.trim_matches('"')).is_absolute() {
        return Err("could not locate the installed chat helper".into());
    }
    Ok(format!("{cli} chat hook --harness antigravity"))
}

pub fn key() -> &'static str {
    &super::brand().plugin_id
}

pub fn desired(command: &str) -> Value {
    let mut hooks = Map::new();
    hooks.insert("enabled".into(), Value::Bool(true));
    for event in EVENTS {
        hooks.insert(
            event.to_string(),
            serde_json::json!([{
                "type": "command",
                "command": command,
                "timeout": 10
            }]),
        );
    }
    Value::Object(hooks)
}

pub fn owned(value: &Value, command: &str) -> bool {
    value.get(key()) == Some(&desired(command))
}

pub fn write(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())? + "\n";
    rightkit_fs::atomic_write_with(
        path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, text.as_bytes()),
    )
    .map_err(|e| e.to_string())
}

pub fn found(file: &Path) -> bool {
    file.is_file()
        || super::super::antigravity::agy_path().is_some()
        || ["antigravity", "antigravity-ide"]
            .iter()
            .any(|d| crate::chat::account_home().join(".gemini").join(d).is_dir())
}

pub fn apply(uninstall: bool, dry: bool) -> Change {
    let file = path();
    if !found(&file) {
        return Change {
            target: PRODUCT.into(),
            path: file.display().to_string(),
            action: "skipped".into(),
            note: "Antigravity CLI isn't installed here".into(),
        };
    }
    let command = match command() {
        Ok(c) => c,
        Err(e) => return failed(&file, e),
    };
    let existing = match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() => value,
            Ok(_) => return failed(&file, "hooks.json root must be an object".into()),
            Err(e) => return failed(&file, format!("hooks.json is malformed: {e}")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(e) => return failed(&file, format!("couldn't read hooks.json: {e}")),
    };
    let present = existing.get(key());
    if !uninstall {
        if present.is_some() {
            if !owned(&existing, &command) {
                return failed(
                    &file,
                    "existing Antigravity hooks are customized; left in place".into(),
                );
            }
            return Change {
                target: PRODUCT.into(),
                path: file.display().to_string(),
                action: "unchanged".into(),
                note: "already installed".into(),
            };
        }
        if dry {
            return changed(&file, "dry run: nothing written");
        }
        let mut next = existing;
        next[key()] = desired(&command);
        match write(&file, &next) {
            Ok(()) => changed(&file, "installed Antigravity hooks"),
            Err(e) => failed(&file, e),
        }
    } else {
        let Some(_) = present else {
            return Change {
                target: PRODUCT.into(),
                path: file.display().to_string(),
                action: "absent".into(),
                note: "Antigravity hooks aren't installed".into(),
            };
        };
        if !owned(&existing, &command) {
            return failed(
                &file,
                "existing Antigravity hooks are customized; left in place".into(),
            );
        }
        if dry {
            return changed(&file, "dry run: nothing changed");
        }
        let mut next = existing;
        if let Some(map) = next.as_object_mut() {
            map.remove(key());
        }
        match write(&file, &next) {
            Ok(()) => changed(&file, "removed Antigravity hooks"),
            Err(e) => failed(&file, e),
        }
    }
}

pub fn changed(path: &Path, note: &str) -> Change {
    Change {
        target: PRODUCT.into(),
        path: path.display().to_string(),
        action: "changed".into(),
        note: note.into(),
    }
}

pub fn failed(path: &Path, note: String) -> Change {
    Change {
        target: PRODUCT.into(),
        path: path.display().to_string(),
        action: "failed".into(),
        note,
    }
}

pub fn installed() -> bool {
    let Ok(text) = std::fs::read_to_string(path()) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    command().is_ok_and(|command| owned(&value, &command))
}

pub fn row() -> Harness {
    let file = path();
    let found = found(&file);
    let state = if !found {
        "notFound"
    } else if installed() {
        "installed"
    } else {
        "found"
    };
    Harness {
        harness: PRODUCT.into(),
        profile: None,
        home: file.display().to_string(),
        found,
        state: state.into(),
        action: String::new(),
        note: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn customized_hooks_are_never_removed_as_ours() {
        let command = "helper chat hook --harness antigravity";
        let mut value = serde_json::json!({"unrelated": {"enabled": true}});
        value[key()] = desired(command);
        assert!(owned(&value, command));
        value[key()]["Stop"][0]["command"] = Value::from("another program");
        assert!(!owned(&value, command));
        value[key()] = desired(command);
        value[key()]["PreToolUse"] = serde_json::json!([]);
        assert!(!owned(&value, command));
    }
}
