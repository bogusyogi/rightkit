use super::*;

// `config get|set|unset|path|export|import` and `provider add|remove`: the settings file from the
// command line, checked against its own schema, so a typo is refused instead of saved.

/// Keys whose value is one of a fixed set.
const CONFIG_CHOICES: &[(&str, &[&str])] = &[
    ("session.effort", &["low", "medium", "high", "xhigh", "max"]),
    // `bypass` is a flag (`--yolo`), never a saved default.
    (
        "permissions.mode",
        &["plan", "ask", "accept-edits", "auto-safe"],
    ),
    (
        "log.level",
        &["off", "error", "warn", "info", "debug", "trace"],
    ),
];

/// Keys that hold a secret: never printed by `get`, never exported.
const CONFIG_SECRETS: &[(&str, &str)] = &[
    ("tools", "web-search-api-key"),
    ("remote", "telegram-token"),
];

fn schema_node<'a>(
    root: &'a serde_json::Value,
    node: &'a serde_json::Value,
) -> &'a serde_json::Value {
    if let Some(name) = node["$ref"].as_str().and_then(|r| r.rsplit('/').next()) {
        for defs in ["$defs", "definitions"] {
            if let Some(found) = root[defs].get(name) {
                return schema_node(root, found);
            }
        }
    }
    for choice in ["anyOf", "allOf", "oneOf"] {
        if let Some(found) = node[choice]
            .as_array()
            .and_then(|all| all.iter().find(|one| one["type"] != "null"))
        {
            return schema_node(root, found);
        }
    }
    node
}

/// The schema of one dotted key, or why there is no such key.
fn schema_of_key<'a>(
    root: &'a serde_json::Value,
    key: &str,
) -> Result<&'a serde_json::Value, String> {
    let mut node = schema_node(root, root);
    let mut seen = Vec::new();
    for part in key.split('.') {
        let next = node["properties"].get(part).or_else(|| {
            let free = &node["additionalProperties"];
            free.is_object().then_some(free)
        });
        let Some(next) = next else {
            let known: Vec<&str> = node["properties"]
                .as_object()
                .map(|all| all.keys().map(String::as_str).collect())
                .unwrap_or_default();
            let under = if seen.is_empty() {
                "config.toml".to_string()
            } else {
                format!("`{}`", seen.join("."))
            };
            return Err(format!(
                "no setting `{key}`: {under} has {}",
                if known.is_empty() {
                    "no keys under it".to_string()
                } else {
                    known.join(", ")
                }
            ));
        };
        node = schema_node(root, next);
        seen.push(part);
    }
    Ok(node)
}

fn schema_type(node: &serde_json::Value) -> &str {
    match &node["type"] {
        serde_json::Value::String(name) => name,
        serde_json::Value::Array(all) => all
            .iter()
            .filter_map(serde_json::Value::as_str)
            .find(|name| *name != "null")
            .unwrap_or(""),
        _ => "",
    }
}

/// The TOML value the text means for this key, or what is wrong with it.
pub(crate) fn config_value(
    schema: &serde_json::Value,
    key: &str,
    text: &str,
) -> Result<toml::Value, String> {
    let node = schema_of_key(schema, key)?;
    if let Some((_, allowed)) = CONFIG_CHOICES.iter().find(|(name, _)| *name == key) {
        if !allowed.contains(&text) {
            return Err(format!("`{key}` takes one of: {}", allowed.join(", ")));
        }
    }
    let wrong = |kind: &str| format!("`{key}` takes {kind}, not `{text}`");
    match schema_type(node) {
        "string" => Ok(toml::Value::String(text.to_string())),
        "boolean" => text
            .parse()
            .map(toml::Value::Boolean)
            .map_err(|_| wrong("true or false")),
        "integer" => text
            .parse()
            .map(toml::Value::Integer)
            .map_err(|_| wrong("a whole number")),
        "number" => text
            .parse()
            .map(toml::Value::Float)
            .map_err(|_| wrong("a number")),
        "array" => {
            let text = text.trim();
            if text.starts_with('[') {
                return format!("v = {text}")
                    .parse::<toml::Table>()
                    .ok()
                    .and_then(|mut table| table.remove("v"))
                    .ok_or_else(|| wrong("a list"));
            }
            Ok(toml::Value::Array(
                text.split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(|item| toml::Value::String(item.to_string()))
                    .collect(),
            ))
        }
        _ => Err(format!(
            "`{key}` holds more than one value: set one of its keys"
        )),
    }
}

fn config_schema_value() -> Result<serde_json::Value, String> {
    let text = rightkit_agent_config::schema::config_json_schema_text()
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

/// `default-model` is a bare model name; the `provider/model` form `--model` takes is turned into it
/// where that cannot change which model is meant.
fn bare_default_model(config: &rightkit_agent_config::HostConfig, text: &str) -> String {
    if let Some((provider, model)) = text.split_once("::").or_else(|| text.split_once('/')) {
        let routed = config
            .provider_routes
            .get(provider)
            .is_some_and(|route| route.model == model);
        if routed || (provider == "openrouter" && model.contains('/')) {
            return model.to_string();
        }
        // `anthropic/claude-…` is also an OpenRouter model id: with a key for the provider itself
        // and none for OpenRouter, the person means their own key.
        if unlisted_provider_base_url(provider).is_some()
            && provider_setup::key_is_set(provider)
            && !provider_setup::key_is_set("openrouter")
        {
            return format!("{provider}::{model}");
        }
    }
    text.to_string()
}

/// A dotted key as the table it lives in and its name there.
pub(crate) fn split_key(key: &str) -> Result<(&str, &str), String> {
    key.rsplit_once('.')
        .ok_or_else(|| format!("write `{key}` as table.key, for example model.default-model"))
}

pub(crate) fn set_config(
    key: &str,
    text: &str,
) -> Result<(toml::Value, std::path::PathBuf), String> {
    let config = load_current_merged_config();
    let text = if key == "model.default-model" {
        bare_default_model(&config, text)
    } else {
        text.to_string()
    };
    let value = config_value(&config_schema_value()?, key, &text)?;
    let (table, name) = split_key(key)?;
    let path = write_user_config_key(table, name, Some(&value))?;
    if key == "model.default-model" {
        // A model picked earlier in the terminal would otherwise still win over this.
        if let Some(picked) = model_selection_path() {
            let _ = std::fs::remove_file(picked);
        }
    }
    Ok((value, path))
}

/// The user file without the keys that hold secrets, and the names of those left out.
fn exported_config(text: &str) -> Result<(String, Vec<String>), String> {
    let mut text = text.to_string();
    let mut left_out = Vec::new();
    for (table, key) in CONFIG_SECRETS {
        let parsed: toml::Table = text
            .parse()
            .map_err(|error| format!("config.toml does not parse: {error}"))?;
        if parsed.get(*table).and_then(|t| t.get(key)).is_some() {
            text = edit_config_text(&text, table, key, None)?;
            left_out.push(format!("{table}.{key}"));
        }
    }
    Ok((text, left_out))
}

/// Every key of an imported file must be a setting with a value of its kind.
fn check_config_table(
    schema: &serde_json::Value,
    prefix: &str,
    table: &toml::Table,
) -> Result<(), String> {
    for (name, value) in table {
        let key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let node = schema_of_key(schema, &key)?;
        match value {
            toml::Value::Table(inner) => check_config_table(schema, &key, inner)?,
            _ => {
                if let Some((_, allowed)) = CONFIG_CHOICES.iter().find(|(name, _)| *name == key) {
                    if !value
                        .as_str()
                        .is_some_and(|text| allowed.contains(&text) || text == "bypass")
                    {
                        return Err(format!("`{key}` takes one of: {}", allowed.join(", ")));
                    }
                }
                let fits = match schema_type(node) {
                    "string" => value.is_str(),
                    "boolean" => value.is_bool(),
                    "integer" => value.is_integer(),
                    "number" => value.is_integer() || value.is_float(),
                    "array" => value.is_array(),
                    _ => true,
                };
                if !fits {
                    return Err(format!("`{key}` has a value of the wrong kind"));
                }
            }
        }
    }
    Ok(())
}

fn import_config(file: &str) -> Result<std::path::PathBuf, String> {
    let text = std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
    let table: toml::Table = text.parse().map_err(|error| format!("{file}: {error}"))?;
    check_config_table(&config_schema_value()?, "", &table)
        .map_err(|error| format!("{file}: {error}"))?;
    let path = user_config_file().ok_or("no state folder for this user")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    if path.exists() {
        std::fs::copy(&path, path.with_extension("toml.bak")).map_err(|error| error.to_string())?;
    }
    write_state_file(&path, text.as_bytes())?;
    Ok(path)
}

pub(crate) fn cli_config(command: ConfigCommand) -> i32 {
    match run_config_command(command) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

fn run_config_command(command: ConfigCommand) -> Result<(), String> {
    match command {
        ConfigCommand::Path => {
            println!(
                "{}",
                user_config_file()
                    .ok_or("no state folder for this user")?
                    .display()
            );
        }
        ConfigCommand::Get { key } => {
            let merged = redacted_merged_config_view().map_err(|error| error.to_string())?;
            let merged = serde_json::to_value(merged).map_err(|error| error.to_string())?;
            let mut value = &merged;
            if let Some(key) = &key {
                schema_of_key(&config_schema_value()?, key)?;
                for part in key.split('.') {
                    value = &value[part];
                }
            }
            match value {
                serde_json::Value::String(text) => println!("{text}"),
                other => println!(
                    "{}",
                    serde_json::to_string_pretty(other).unwrap_or_default()
                ),
            }
        }
        ConfigCommand::Set { key, value } => {
            let (value, path) = set_config(&key, &value)?;
            println!("{key} = {value}   ({})", path.display());
        }
        ConfigCommand::Unset { key } => {
            schema_of_key(&config_schema_value()?, &key)?;
            let (table, name) = split_key(&key)?;
            let path = write_user_config_key(table, name, None)?;
            println!("{key} unset   ({})", path.display());
        }
        ConfigCommand::Export { file } => {
            let path = user_config_file().ok_or("no state folder for this user")?;
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(error) => return Err(format!("{}: {error}", path.display())),
            };
            let (text, left_out) = exported_config(&text)?;
            match file {
                Some(file) => {
                    std::fs::write(&file, text).map_err(|error| format!("{file}: {error}"))?
                }
                None => print!("{text}"),
            }
            let app = crate::host_identity::app();
            eprintln!(
                "keys and sign-ins are not in this file: add them on the other machine with `{app} login`{}",
                if left_out.is_empty() {
                    String::new()
                } else {
                    format!("; left out: {}", left_out.join(", "))
                }
            );
        }
        ConfigCommand::Import { file } => {
            let path = import_config(&file)?;
            println!(
                "imported into {} (the file before is kept as config.toml.bak)",
                path.display()
            );
        }
    }
    Ok(())
}

/// The newest log file of this program, when one has lines.
fn newest_log() -> Option<String> {
    let dir = crate::cli_log::log_dir()?;
    let prefix = format!("{}.", crate::host_identity::app());
    let newest = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with(&prefix) && name.ends_with(".jsonl")
        })
        .filter(|entry| entry.metadata().is_ok_and(|meta| meta.len() > 0))
        .map(|entry| entry.path())
        .max()?;
    std::fs::read_to_string(newest).ok()
}

/// The last `lines` of the log, or how to get one.
pub(crate) fn log_tail(lines: usize) -> String {
    match newest_log() {
        Some(text) => {
            let all: Vec<&str> = text.lines().collect();
            all[all.len().saturating_sub(lines)..].join("\n")
        }
        None if crate::cli_log::configured_level().is_none() => format!(
            "no log file: turn it on with `{} config set log.level info --yes`",
            crate::host_identity::app()
        ),
        None => "nothing logged yet".to_string(),
    }
}

/// `logs` with no session: the folder, and the end of the newest log file.
pub(crate) fn show_log_file() -> i32 {
    let Some(dir) = crate::cli_log::log_dir() else {
        eprintln!("no state folder for this user");
        return 1;
    };
    println!("{}", dir.display());
    if newest_log().is_some() {
        println!("{}", log_tail(40));
    } else {
        eprintln!("{}", log_tail(40));
    }
    0
}

/// Where the value of a `table.key` setting comes from.
pub(crate) fn setting_source(key: &str, workspace: Option<&str>) -> &'static str {
    let has = |path: std::path::PathBuf| {
        let Some(table) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok())
        else {
            return false;
        };
        let mut value = Some(&toml::Value::Table(table)).cloned();
        for part in key.split('.') {
            value = value.and_then(|value| value.get(part).cloned());
        }
        value.is_some()
    };
    if workspace.is_some_and(|root| {
        has(std::path::Path::new(root)
            .join(rightkit_agent_config::state_dir_name())
            .join("config.toml"))
    }) {
        "workspace"
    } else if user_config_file().is_some_and(has) {
        "config.toml"
    } else {
        "default"
    }
}

/// `provider add`: one `[provider-routes.NAME]` table.
pub(crate) fn add_provider(
    name: &str,
    base_url: &str,
    model: &str,
    protocol: Option<&str>,
    key_env: Option<&str>,
) -> Result<std::path::PathBuf, String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("a provider name is letters, digits, `-` and `_`".to_string());
    }
    if cli_provider_ids().contains(&name) {
        return Err(format!(
            "`{name}` is a built-in provider: choose another name"
        ));
    }
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err("--base-url starts with http:// or https://".to_string());
    }
    // A key is named, never given: the value stays in the environment or the key store.
    if key_env.is_some_and(|env| {
        env.is_empty()
            || !env
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    }) {
        return Err("--key-env takes the NAME of an environment variable, not the key".to_string());
    }
    let table = format!("provider-routes.{name}");
    let text = |value: &str| toml::Value::String(value.to_string());
    let mut path = write_user_config_key(&table, "base-url", Some(&text(base_url)))?;
    write_user_config_key(&table, "model", Some(&text(model)))?;
    write_user_config_key(&table, "display-name", Some(&text(name)))?;
    if let Some(protocol) = protocol {
        write_user_config_key(&table, "protocol", Some(&text(protocol)))?;
    }
    write_user_config_key(
        &table,
        "api-key-required",
        Some(&toml::Value::Boolean(key_env.is_some())),
    )?;
    if let Some(env) = key_env {
        path = write_user_config_key(&table, "api-key-env", Some(&text(env)))?;
    }
    Ok(path)
}

pub(crate) fn cli_provider_add(
    name: &str,
    base_url: &str,
    model: &str,
    protocol: Option<&str>,
    key_env: Option<&str>,
) -> i32 {
    match add_provider(name, base_url, model, protocol, key_env) {
        Ok(path) => {
            println!("Provider {name} added to {}.", path.display());
            println!(
                "Use it: {app} config set model.default-model {name}/{model} --yes",
                app = crate::host_identity::app()
            );
            0
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

pub(crate) fn cli_provider_remove(name: &str) -> i32 {
    match remove_user_config_table(&format!("provider-routes.{name}")) {
        Ok(true) => {
            println!("Provider {name} removed.");
            0
        }
        Ok(false) => {
            eprintln!("`{name}` is not a provider you added");
            2
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

#[cfg(test)]
mod config_command_tests {
    use super::{config_schema_value, config_value, exported_config};

    #[test]
    fn a_wrong_key_or_value_is_refused_with_the_right_ones() {
        let schema = config_schema_value().unwrap();
        assert!(config_value(&schema, "session.effort", "high").is_ok());
        let error = config_value(&schema, "session.effort", "turbo").unwrap_err();
        assert!(error.contains("low, medium, high"), "{error}");
        let error = config_value(&schema, "model.defaul-model", "x").unwrap_err();
        assert!(error.contains("default-model"), "{error}");
        assert!(config_value(&schema, "tui.vim", "yes").is_err());
        assert_eq!(
            config_value(&schema, "model.max-tokens", "100").unwrap(),
            toml::Value::Integer(100)
        );
        assert!(config_value(&schema, "provider-routes.mine.base-url", "http://h/v1").is_ok());
        assert!(config_value(&schema, "permissions.mode", "bypass").is_err());
    }

    #[test]
    fn an_export_carries_no_secret() {
        let (text, left_out) = exported_config(
            "[remote]\ntelegram-token = \"s3cret\"\n[model]\ndefault-model = \"m\"\n",
        )
        .unwrap();
        assert!(!text.contains("s3cret") && text.contains("default-model"));
        assert_eq!(left_out, ["remote.telegram-token"]);
    }
}
