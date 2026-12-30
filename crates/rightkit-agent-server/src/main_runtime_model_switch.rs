use super::*;

// Models and providers turned off, and single-key edits of the user's config.toml.
//
// Off means off: not listed, not offered, and a route that names one is not built. The lists live
// in the user file (`model.disabled`, `model.disabled-providers`), so the terminal screen, the
// commands and a copied file all say the same.

fn toml_key_line(line: &str, key: &str) -> bool {
    line.trim_start()
        .strip_prefix(key)
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// The lines `[start, end)` that the assignment beginning at `start` covers (a multi-line array).
fn toml_value_end(lines: &[&str], start: usize) -> usize {
    let mut text = String::new();
    for (end, line) in lines.iter().enumerate().skip(start) {
        text.push_str(line);
        text.push('\n');
        if text.parse::<toml::Table>().is_ok() {
            return end + 1;
        }
    }
    start + 1
}

/// `body` with `[table] key` set to `value`, or removed when `value` is `None`. Every other line,
/// comments too, is kept. An edit that would change anything else is refused.
pub(crate) fn edit_config_text(
    body: &str,
    table: &str,
    key: &str,
    value: Option<&toml::Value>,
) -> Result<String, String> {
    let before: toml::Table = body
        .parse()
        .map_err(|error| format!("config.toml does not parse, so it was not changed: {error}"))?;
    let lines: Vec<&str> = body.lines().collect();
    let header = format!("[{table}]");
    let head = lines
        .iter()
        .position(|line| line.split('#').next().unwrap_or("").trim() == header);
    let mut out: Vec<String> = lines.iter().map(|line| (*line).to_string()).collect();
    let assignment = value.map(|value| format!("{key} = {value}"));
    match head {
        Some(head) => {
            let end = lines[head + 1..]
                .iter()
                .position(|line| line.trim_start().starts_with('['))
                .map_or(lines.len(), |at| head + 1 + at);
            match (head + 1..end).find(|&at| toml_key_line(lines[at], key)) {
                Some(at) => {
                    let stop = toml_value_end(&lines, at);
                    out.splice(at..stop, assignment);
                }
                None => {
                    if let Some(assignment) = assignment {
                        out.insert(head + 1, assignment);
                    }
                }
            }
        }
        None => {
            if let Some(assignment) = assignment {
                if !out.is_empty() {
                    out.push(String::new());
                }
                out.push(header);
                out.push(assignment);
            }
        }
    }
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    // What the file now says must be what it said before, with this one key set.
    let mut wanted = before;
    let mut entry = &mut wanted;
    for part in table.split('.') {
        let next = entry
            .entry(part.to_string())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let Some(next) = next.as_table_mut() else {
            return Err(format!("`{table}` is not a table in config.toml"));
        };
        entry = next;
    }
    match value {
        Some(value) => {
            entry.insert(key.to_string(), value.clone());
        }
        None => {
            entry.remove(key);
        }
    }
    let after: toml::Table = text
        .parse()
        .map_err(|_| "config.toml is written in a form this command cannot edit".to_string())?;
    if without_empty_tables(wanted) != without_empty_tables(after) {
        return Err("config.toml is written in a form this command cannot edit".to_string());
    }
    Ok(text)
}

fn without_empty_tables(table: toml::Table) -> toml::Table {
    table
        .into_iter()
        .filter_map(|(key, value)| match value {
            toml::Value::Table(inner) => {
                let inner = without_empty_tables(inner);
                (!inner.is_empty()).then_some((key, toml::Value::Table(inner)))
            }
            value => Some((key, value)),
        })
        .collect()
}

/// Remove a whole `[table]` of the user file; `false` when there is none.
pub(crate) fn remove_user_config_table(table: &str) -> Result<bool, String> {
    let path = user_config_file().ok_or("no state folder for this user")?;
    let body = read_user_config_text(&path)?;
    let header = format!("[{table}]");
    let lines: Vec<&str> = body.lines().collect();
    let Some(head) = lines
        .iter()
        .position(|line| line.split('#').next().unwrap_or("").trim() == header)
    else {
        return Ok(false);
    };
    let end = lines[head + 1..]
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .map_or(lines.len(), |at| head + 1 + at);
    let mut text = [&lines[..head], &lines[end..]].concat().join("\n");
    text.push('\n');
    text.parse::<toml::Table>()
        .map_err(|_| "config.toml is written in a form this command cannot edit".to_string())?;
    write_state_file(&path, text.as_bytes())?;
    Ok(true)
}

pub(crate) fn user_config_file() -> Option<std::path::PathBuf> {
    rightkit_agent_config::state_root().map(|root| root.join("config.toml"))
}

fn read_user_config_text(path: &std::path::Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Set or remove one key of the user file.
pub(crate) fn write_user_config_key(
    table: &str,
    key: &str,
    value: Option<&toml::Value>,
) -> Result<std::path::PathBuf, String> {
    let path = user_config_file().ok_or("no state folder for this user")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    let text = edit_config_text(&read_user_config_text(&path)?, table, key, value)?;
    write_state_file(&path, text.as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// Add `item` to, or take it out of, a list under `[model]` in the user file.
fn set_listed(key: &str, item: &str, listed: bool) -> Result<(), String> {
    let path = user_config_file().ok_or("no state folder for this user")?;
    let table: toml::Table = read_user_config_text(&path)?
        .parse()
        .map_err(|error| format!("{} does not parse: {error}", path.display()))?;
    let mut items: Vec<String> = table
        .get("model")
        .and_then(|model| model.get(key))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect();
    let had = items.iter().any(|have| have == item);
    if had == listed {
        return Ok(());
    }
    items.retain(|have| have != item);
    if listed {
        items.push(item.to_string());
        items.sort();
    }
    let value = (!items.is_empty())
        .then(|| toml::Value::Array(items.into_iter().map(toml::Value::String).collect()));
    write_user_config_key("model", key, value.as_ref()).map(|_| ())
}

pub(crate) fn set_model_off(provider: &str, model: &str, off: bool) -> Result<(), String> {
    set_listed("disabled", &format!("{provider}/{model}"), off)
}

pub(crate) fn set_provider_off(provider: &str, off: bool) -> Result<(), String> {
    set_listed("disabled-providers", provider, off)
}

pub(crate) fn provider_is_off(config: &rightkit_agent_config::HostConfig, provider: &str) -> bool {
    config
        .model
        .disabled_providers
        .iter()
        .any(|off| off == provider)
}

pub(crate) fn model_is_off(
    config: &rightkit_agent_config::HostConfig,
    provider: &str,
    model: &str,
) -> bool {
    let qualified = format!("{provider}/{model}");
    config.model.disabled.iter().any(|off| {
        // `model` may already carry the provider it is asked of.
        *off == qualified || (off == model && model.split('/').next() == Some(provider))
    })
}

/// Why this route may not be used, with the command that allows it again.
pub(crate) fn switched_off(
    config: &rightkit_agent_config::HostConfig,
    provider: &str,
    model: &str,
) -> Option<String> {
    let app = crate::host_identity::app();
    if provider_is_off(config, provider) {
        return Some(format!(
            "provider `{provider}` is turned off; turn it on with `{app} provider enable {provider} --yes`"
        ));
    }
    model_is_off(config, provider, model).then(|| {
        let name = model
            .strip_prefix(&format!("{provider}/"))
            .unwrap_or(model);
        format!("model `{provider}/{name}` is turned off; turn it on with `{app} model enable {provider}/{name} --yes`")
    })
}

#[cfg(test)]
mod model_switch_tests {
    use super::{edit_config_text, model_is_off, switched_off};

    fn list(items: &[&str]) -> toml::Value {
        toml::Value::Array(
            items
                .iter()
                .map(|s| toml::Value::String((*s).into()))
                .collect(),
        )
    }

    #[test]
    fn one_key_changes_and_comments_stay() {
        let body = "# mine\n[model]\ndefault-model = \"a\" # why\ndisabled = [\n  \"x/y\",\n]\n\n[session]\neffort = \"low\"\n";
        let text =
            edit_config_text(body, "model", "disabled", Some(&list(&["x/y", "x/z"]))).unwrap();
        assert!(text.contains("# mine") && text.contains("default-model = \"a\" # why"));
        assert!(
            text.contains("disabled = [\"x/y\", \"x/z\"]") && text.contains("effort = \"low\"")
        );
        let text = edit_config_text(&text, "model", "disabled", None).unwrap();
        assert!(!text.contains("disabled") && text.contains("# mine"));
    }

    #[test]
    fn a_missing_table_is_added_and_a_broken_file_is_left_alone() {
        let text = edit_config_text("", "model", "disabled", Some(&list(&["a/b"]))).unwrap();
        assert_eq!(text, "[model]\ndisabled = [\"a/b\"]\n");
        assert!(edit_config_text("[model\n", "model", "disabled", None).is_err());
    }

    #[test]
    fn off_is_per_provider_and_says_how_to_undo() {
        let mut config = rightkit_agent_config::HostConfig::default();
        config.model.disabled = vec!["openrouter/deepseek/v4".into(), "openai/gpt".into()];
        assert!(model_is_off(&config, "openrouter", "deepseek/v4"));
        assert!(model_is_off(
            &config,
            "openrouter",
            "openrouter/deepseek/v4"
        ));
        // Another provider's model of the same name stays on.
        assert!(!model_is_off(&config, "openrouter", "openai/gpt"));
        assert!(
            switched_off(&config, "openai", "gpt")
                .unwrap()
                .contains("model enable openai/gpt")
        );
        config.model.disabled_providers = vec!["minimax".into()];
        assert!(
            switched_off(&config, "minimax", "m")
                .unwrap()
                .contains("provider enable minimax")
        );
    }
}
