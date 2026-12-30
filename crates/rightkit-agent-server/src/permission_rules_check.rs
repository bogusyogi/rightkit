//! Permission rules that are written wrong. A deny rule that cannot be read protects nothing, so a
//! settings file holding one stops the run with its text: the loader alone drops a glob that does
//! not parse, ignores a key it does not know (`deny-read-glob`) and only warns about a project file
//! that is not TOML, and in each case the file the rule named was read.

use std::path::{Path, PathBuf};

const PERMISSION_KEYS: [&str; 4] = ["mode", "deny-read-globs", "deny-write-globs", "abac-yaml"];

/// What is wrong with the permission rules of the user's settings file and of the project's, one
/// line a fault. Empty when every rule can be applied. A missing file has no fault.
pub(crate) fn permission_rule_problems(workspace: &Path) -> Vec<String> {
    let mut files: Vec<(PathBuf, bool)> = Vec::new();
    if !rightkit_agent_config::cli_flags::ignore_user_config() {
        if let Some(root) = rightkit_agent_config::state_root() {
            files.push((root.join("config.toml"), false));
        }
    }
    let project = rightkit_agent_config::project_root_for_config(workspace)
        .join(rightkit_agent_config::state_dir_name())
        .join("config.toml");
    if !files.iter().any(|(path, _)| *path == project) {
        files.push((project, true));
    }
    let mut problems = Vec::new();
    for (path, of_project) in files {
        match std::fs::read_to_string(&path) {
            Ok(text) => problems.extend(
                file_problems(&text, of_project)
                    .into_iter()
                    .map(|problem| format!("{}: {problem}", path.display())),
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => problems.push(format!("{}: cannot be read: {error}", path.display())),
        }
    }
    problems
}

/// The faults of one file's text. A project file's text may come from anyone, so an error in its
/// TOML names the place and does not quote it.
fn file_problems(text: &str, of_project: bool) -> Vec<String> {
    let table = match toml::from_str::<toml::Table>(text)
        .and_then(|table| toml::from_str::<rightkit_agent_config::HostConfig>(text).map(|_| table))
    {
        Ok(table) => table,
        Err(error) => {
            let why = if of_project {
                let at = error.span().map_or(0, |span| span.start);
                let line = text.as_bytes()[..at.min(text.len())]
                    .iter()
                    .filter(|byte| **byte == b'\n')
                    .count()
                    + 1;
                format!("line {line}")
            } else {
                error.to_string().trim_end().to_string()
            };
            return vec![format!("the file cannot be read as settings ({why})")];
        }
    };
    let mut problems = Vec::new();
    for key in table.keys() {
        let lower = key.to_ascii_lowercase();
        if key != "permissions" && (lower.starts_with("permi") || lower.starts_with("deny")) {
            problems.push(format!(
                "`{key:.60}` is not a setting; permission rules go under [permissions]"
            ));
        }
    }
    let Some(permissions) = table.get("permissions").and_then(toml::Value::as_table) else {
        return problems;
    };
    for (key, value) in permissions {
        if !PERMISSION_KEYS.contains(&key.as_str()) {
            problems.push(format!(
                "[permissions] has no key `{key:.60}`; the keys are {}",
                PERMISSION_KEYS.join(", ")
            ));
            continue;
        }
        if !key.starts_with("deny-") {
            continue;
        }
        for glob in value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
        {
            if let Err(error) =
                rightkit_agent_policy::DenyGlobSet::with_patterns([glob.to_string()], [])
            {
                problems.push(format!(
                    "[permissions] {key}: {glob:?} is not a glob: {error}"
                ));
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::file_problems;

    #[test]
    fn a_rule_that_cannot_be_applied_is_named() {
        for text in [
            "[permissions]\ndeny-read-globs = [\"**/private-notes.[txt\"]\n",
            "[permissions]\ndeny-read-globs = [\"**/[oops\", \"**/a.txt\"]\n",
            "[permissions]\ndeny-read-glob = [\"**/a.txt\"]\n",
            "[permissions]\ndeny_write_globs = [\"**/a.txt\"]\n",
            "[permission]\ndeny-read-globs = [\"**/a.txt\"]\n",
            "deny-read-globs = [\"**/a.txt\"]\n",
            "[permissions]\ndeny-read-globs = \"**/a.txt\"\n",
            "[permissions\n",
        ] {
            assert!(!file_problems(text, true).is_empty(), "{text}");
        }
    }

    #[test]
    fn good_rules_and_other_settings_have_no_fault() {
        let text = "[permissions]\nmode = \"ask\"\ndeny-read-globs = [\"**/private-notes.txt\"]\ndeny-write-globs = [\"**/*.lock\"]\n";
        assert_eq!(file_problems(text, false), Vec::<String>::new());
        assert_eq!(file_problems("", true), Vec::<String>::new());
    }
}
