use super::{CommandError, CommandResult};
use clap::Args;
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Debug, Args)]
pub struct InitArgs {
    #[arg(default_value = ".")]
    pub root: PathBuf,
    #[arg(long)]
    pub json: bool,
    /// Write the scaffolding. Without it (the default) nothing is written.
    #[arg(long)]
    pub write: bool,
    /// Preview only, even when --write is also given.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

pub fn run(args: InitArgs) -> CommandResult {
    let requested_root = if args.root.is_absolute() {
        args.root.clone()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(&args.root)
            .components()
            .collect()
    };
    let root = std::fs::canonicalize(&requested_root).map_err(|_| {
        CommandError::usage(format!("root does not exist: {}", requested_root.display()))
    })?;
    let root = super::display_path(&root);
    let config_path = root.join(&super::command_host().config_file);
    let gitignore_path = root.join(".gitignore");
    // Preview unless --write (Node parity). --dry-run forces preview even with --write.
    let dry_run = args.dry_run || !args.write;
    if dry_run {
        let would_write = json!([
            {
                "path": config_path,
                "reason": "repository audit configuration (profile, providers, policy, limits)"
            },
            {
                "path": gitignore_path,
                "reason": format!("append {}", ignore_entries().join(", "))
            }
        ]);
        return Ok(json!({
            "schemaVersion": 1,
            "kind": "legion-init-preview",
            "root": root,
            "dryRun": true,
            "wouldWrite": would_write,
        }));
    }
    // Read before anything is written. Only a missing file is empty: one that cannot be read, or is
    // not UTF-8, would otherwise be replaced by the two entries.
    let existing = match std::fs::read_to_string(&gitignore_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(super::io_error(format!(
                "{} was left as it is: {error}",
                gitignore_path.display()
            )))
        }
    };
    // `wrote` lists only the files this call actually changed.
    let mut wrote = Vec::new();
    if !config_path.is_file() {
        let config = json!({
            "schemaVersion": 1,
            "profile": "standard",
            "providers": { "require": [], "disable": [] },
            "limits": {
                "providerTimeoutMs": 120000,
                "maxOutputBytes": 8388608,
                "maxConcurrency": 4
            },
            "policy": {
                "failOn": ["critical", "high"],
                "baseline": null,
                "acceptedRisk": null
            },
            "outputs": ["json", "sarif", "markdown"]
        });
        write_pretty_json(&config_path, &config)?;
        wrote.push(json!(config_path));
    }
    let entries = ignore_entries();
    // An entry counts as present only as a whole line, so `# .audit/` does not hide `.audit/`.
    let present: Vec<&str> = existing.lines().map(str::trim).collect();
    let additions = entries
        .iter()
        .filter(|entry| !present.contains(&entry.trim()))
        .collect::<Vec<_>>();
    if !additions.is_empty() {
        let mut payload = existing;
        if !payload.ends_with('\n') && !payload.is_empty() {
            payload.push('\n');
        }
        payload.push('\n');
        for entry in additions {
            payload.push_str(entry);
            payload.push('\n');
        }
        std::fs::write(&gitignore_path, payload).map_err(super::io_error)?;
        wrote.push(json!(gitignore_path));
    }
    Ok(json!({
        "schemaVersion": 1,
        "kind": "legion-init-preview",
        "root": root,
        "dryRun": false,
        "wrote": wrote,
    }))
}

fn write_pretty_json(path: &Path, value: &serde_json::Value) -> Result<(), CommandError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(super::io_error)?;
    let mut payload = bytes;
    payload.push(b'\n');
    std::fs::write(path, payload).map_err(super::io_error)
}

fn ignore_entries() -> Vec<String> {
    vec![
        format!("{}/", super::command_host().workspace_dir),
        ".audit/".to_string(),
    ]
}

#[cfg(test)]
mod gitignore_tests {
    use super::*;

    #[test]
    fn a_gitignore_that_is_not_text_is_left_as_it_is() {
        let dir = std::env::temp_dir().join(format!("rk-init-ignore-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".gitignore");
        std::fs::write(&path, b"keep\n\xff\n").unwrap();
        let ran = run(InitArgs {
            root: dir.clone(),
            json: false,
            write: true,
            dry_run: false,
        });
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(ran.is_err());
        assert_eq!(kept, b"keep\n\xff\n");
    }
}
