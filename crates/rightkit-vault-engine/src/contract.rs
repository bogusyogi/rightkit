//! What an app that hosts the vault offers an agent on the command line (feature `assembly`): its engine program
//! ([`crate::assembly`]) and its client of the broker (`rightkit_vault_cli`), as the typed declaration of
//! `rightkit-agent-tools`. A stored secret leaves only through the four tools that need the owner's approval in the
//! window, once for each run.
//!
//! The app gives every name, its own version and every sentence about a tool; the exit codes, the effects, the
//! arguments and the output shapes are here. The app's [`EngineConfig::contract`](crate::assembly::EngineConfig)
//! calls [`declaration`].

use rightkit_agent_tools::app_contract::{
    AppContract, AppEffect, AppTool, ToolUse, APP_CONTRACT_SCHEMA_ID, APP_CONTRACT_VERSION,
};
use rightkit_password_vault::client::Status;
use rightkit_vault_native_host::commands::STATUS as BROWSER_STATUS;
use serde_json::{json, Map, Value};

/// What the declaration states about the app.
#[derive(Debug, Clone)]
pub struct ContractApp<'a> {
    /// The engine's program name. It is also the contract's app name.
    pub engine: &'a str,
    /// The command-line client's program name.
    pub client: &'a str,
    /// The scheme of the client's secret references: `scheme://collection/item/field`.
    pub scheme: &'a str,
    /// The app's own version. Never this crate's.
    pub version: &'a str,
    /// The app's bundle and code-signing identifier.
    pub bundle_id: &'a str,
    /// The platforms the app ships on.
    pub platforms: &'a [&'a str],
    /// The app's conventions for a caller, as a JSON object.
    pub conventions: Value,
    pub summaries: ContractSummaries<'a>,
}

/// The sentence that says what each tool does. The last nine are the client's commands.
#[derive(Debug, Clone, Copy)]
pub struct ContractSummaries<'a> {
    pub doctor: &'a str,
    pub browser_status: &'a str,
    pub status: &'a str,
    pub lock: &'a str,
    pub list: &'a str,
    pub matches: &'a str,
    pub generate: &'a str,
    pub read: &'a str,
    pub totp: &'a str,
    pub run: &'a str,
    pub inject: &'a str,
}

/// Every status of the client's answer, with what its exit code means.
const STATUSES: [(Status, &str); 7] = [
    (Status::Ok, "ok"),
    (Status::ApprovalRequired, "approval required"),
    (Status::Denied, "denied"),
    (Status::Unavailable, "unavailable"),
    (Status::Expired, "expired"),
    (Status::InvalidRequest, "invalid request"),
    (Status::TransportFailure, "transport failure"),
];

/// The contract of the app described by `app`, checked by its own rules.
pub fn declaration(app: &ContractApp<'_>) -> Result<AppContract, String> {
    let contract = AppContract {
        contract: format!("{}-cli", app.engine),
        contract_version: APP_CONTRACT_VERSION,
        schema: APP_CONTRACT_SCHEMA_ID.to_string(),
        app: app.engine.to_string(),
        app_version: app.version.to_string(),
        bundle_id: app.bundle_id.to_string(),
        platforms: app.platforms.iter().map(|name| name.to_string()).collect(),
        exit_codes: exit_codes(app),
        conventions: app.conventions.clone(),
        tools: tools(app),
        obligations: None,
    };
    contract.validate()?;
    Ok(contract)
}

/// The engine's codes are those of [`crate::assembly`]; the client's are those of [`Status::exit_code`].
fn exit_codes(app: &ContractApp<'_>) -> Value {
    let client: Map<String, Value> = STATUSES
        .iter()
        .map(|(status, meaning)| (status.exit_code().to_string(), json!(meaning)))
        .collect();
    json!({
        (app.engine): { "0": "ok", "1": "state not reached", "2": "refused or bad usage", "3": "no result known" },
        (app.client): client,
    })
}

fn tools(app: &ContractApp<'_>) -> Vec<AppTool> {
    let one = |about: &str| json!({ "type": "array", "items": { "type": "string", "description": about }, "minItems": 1, "maxItems": 1 });
    let none = || json!({ "type": "array", "maxItems": 0 });
    let command = |word: &str| format!("{} {word}", app.client);
    let about = &app.summaries;
    vec![
        AppTool::for_use("doctor", about.doctor, none(), doctor(), ToolUse::Read),
        AppTool::for_use(
            BROWSER_STATUS,
            about.browser_status,
            none(),
            browsers(),
            ToolUse::Read,
        ),
        AppTool::for_use(
            &command("status"),
            about.status,
            none(),
            outcome(vault_status()),
            ToolUse::Read,
        ),
        AppTool::for_use(
            &command("lock"),
            about.lock,
            none(),
            outcome(vault_status()),
            ToolUse::Lock,
        ),
        AppTool::for_use(
            &command("list"),
            about.list,
            json!({
                "type": "array",
                "description": "nothing, or --query and the words to filter by",
                "oneOf": [
                    { "maxItems": 0 },
                    { "prefixItems": [{ "const": "--query" }, { "type": "string" }], "minItems": 2, "maxItems": 2 },
                ],
            }),
            outcome(items()),
            ToolUse::Read,
        ),
        AppTool::for_use(
            &command("match"),
            about.matches,
            one("a URL or an https origin"),
            outcome(items()),
            ToolUse::Read,
        ),
        AppTool::for_use(
            &command("generate"),
            about.generate,
            json!({ "type": "array", "description": "--length <n> and --no-symbols, each at most once", "maxItems": 3 }),
            outcome(generated()),
            ToolUse::Generate,
        ),
        AppTool::for_use(
            &command("read"),
            about.read,
            one(&format!("{}://collection/item/field", app.scheme)),
            plain(),
            ToolUse::Secret(AppEffect::Read),
        ),
        AppTool::for_use(
            &command("totp"),
            about.totp,
            one("collection/item"),
            plain(),
            ToolUse::Secret(AppEffect::Read),
        ),
        AppTool::for_use(
            &command("run"),
            about.run,
            json!({ "type": "array", "description": "[--env-file <path>] -- <program> [arguments]", "minItems": 2 }),
            plain(),
            ToolUse::Secret(AppEffect::Write),
        ),
        AppTool::for_use(
            &command("inject"),
            about.inject,
            json!({ "type": "array", "description": "--in <template> [--out <file> [--force]]", "minItems": 2, "maxItems": 5 }),
            plain(),
            ToolUse::Secret(AppEffect::Write),
        ),
    ]
}

/// An object whose `required` members are always there.
fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// The line the client prints for a command that prints no secret of the vault (`client::Outcome`): `result` when it
/// is ok, `error_code` when not.
fn outcome(result: Value) -> Value {
    let statuses: Vec<Status> = STATUSES.iter().map(|(status, _)| *status).collect();
    object(
        json!({
            "version": { "type": "integer" },
            "request_id": { "type": "string" },
            "status": { "enum": statuses },
            "error_code": { "type": "string" },
            "result": result,
        }),
        &["version", "request_id", "status"],
    )
}

/// The `doctor` answer of [`crate::assembly`].
fn doctor() -> Value {
    object(
        json!({
            "ok": { "type": "boolean" },
            "engine": { "type": "string" },
            "identity": { "type": "string" },
            "version": { "type": "string" },
            "contract_version": { "type": "integer" },
            "app_data": { "type": "string" },
            "dry_run": { "type": "boolean" },
            "methods": strings(),
        }),
        &[
            "ok",
            "engine",
            "identity",
            "version",
            "contract_version",
            "app_data",
            "dry_run",
            "methods",
        ],
    )
}

fn browsers() -> Value {
    let browser = object(
        json!({ "browser": { "type": "string" }, "state": { "type": "string" } }),
        &["browser", "state"],
    );
    object(
        json!({ "browsers": { "type": "array", "items": browser } }),
        &["browsers"],
    )
}

fn vault_status() -> Value {
    let device = object(
        json!({
            "state": { "type": "string" },
            "mechanism": { "type": "string" },
            "less_protected": { "type": "boolean" },
        }),
        &["state", "mechanism", "less_protected"],
    );
    object(
        json!({
            "exists": { "type": "boolean" },
            "unlocked": { "type": "boolean" },
            "has_secret_key": { "type": "boolean" },
            "device_unlock": device,
            "account": { "type": "string" },
        }),
        &["exists", "unlocked", "has_secret_key", "device_unlock"],
    )
}

fn items() -> Value {
    let codes = object(
        json!({ "totp": { "type": "boolean" }, "hotp": { "type": "boolean" }, "recovery": { "type": "boolean" } }),
        &["totp", "hotp", "recovery"],
    );
    let item = object(
        json!({
            "id": { "type": "string" },
            "collection": { "type": "string" },
            "kind": { "type": "string" },
            "title": { "type": "string" },
            "username": { "type": ["string", "null"] },
            "origins": strings(),
            "fields": { "type": "object", "additionalProperties": { "type": "string" } },
            "secret_fields": strings(),
            "hidden_fields": strings(),
            "codes": codes,
            "revision": { "type": "integer" },
            "updated_at": { "type": "integer" },
            "meta": { "type": "object" },
        }),
        &[
            "id",
            "collection",
            "kind",
            "title",
            "username",
            "origins",
            "fields",
            "secret_fields",
            "hidden_fields",
            "codes",
            "revision",
            "updated_at",
            "meta",
        ],
    );
    object(
        json!({ "items": { "type": "array", "items": item } }),
        &["items"],
    )
}

fn generated() -> Value {
    object(
        json!({ "value": { "type": "string" }, "entropy_bits": { "type": "number" } }),
        &["value", "entropy_bits"],
    )
}

fn strings() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn plain() -> Value {
    json!({ "type": "string" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_names_reach_their_own_places_and_the_codes_are_the_clients() {
        let contract = declaration(&ContractApp {
            engine: "tv-engine",
            client: "tv",
            scheme: "tvref",
            version: "9.8.7",
            bundle_id: "com.example.tv",
            platforms: &["macos"],
            conventions: json!({ "output": "one object" }),
            summaries: ContractSummaries {
                doctor: "doctor",
                browser_status: "browsers",
                status: "status",
                lock: "lock",
                list: "list",
                matches: "match",
                generate: "generate",
                read: "read",
                totp: "totp",
                run: "run",
                inject: "inject",
            },
        });
        let wire = contract
            .and_then(|contract| contract.export())
            .and_then(|json| serde_json::from_str::<Value>(&json).map_err(|e| e.to_string()))
            .unwrap_or_default();

        assert_eq!(wire["contract"], "tv-engine-cli");
        assert_eq!(wire["app_version"], "9.8.7");
        assert_eq!(
            wire["exit_codes"]["tv"],
            json!({
                "0": "ok", "10": "approval required", "11": "denied", "12": "unavailable", "13": "expired",
                "14": "invalid request", "15": "transport failure",
            })
        );
        // Name, summary and approval together: a summary given to the wrong tool fails here.
        let tools: Vec<(&str, &str, &str)> = wire["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| {
                        Some((
                            tool["name"].as_str()?,
                            tool["summary"].as_str()?,
                            tool["approval"].as_str()?,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            tools,
            [
                ("doctor", "doctor", "none"),
                ("browser.status", "browsers", "none"),
                ("tv status", "status", "none"),
                ("tv lock", "lock", "none"),
                ("tv list", "list", "none"),
                ("tv match", "match", "none"),
                ("tv generate", "generate", "none"),
                ("tv read", "read", "in_app"),
                ("tv totp", "totp", "in_app"),
                ("tv run", "run", "in_app"),
                ("tv inject", "inject", "in_app"),
            ]
        );
        assert_eq!(
            wire["tools"][7]["input_schema"]["items"]["description"],
            "tvref://collection/item/field"
        );
        assert_eq!(
            wire["tools"][2]["output_schema"]["properties"]["status"]["enum"],
            json!([
                "ok",
                "approval_required",
                "denied",
                "unavailable",
                "expired",
                "invalid_request",
                "transport_failure",
            ])
        );
    }
}
