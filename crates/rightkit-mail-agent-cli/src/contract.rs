//! The `contract` declaration: what each verb of the client does. Static data only; building it
//! reads no folder, credential or app.

use crate::AgentCliConfig;
use rightkit_agent_tools::app_contract::{
    AppApproval, AppAvailability, AppContract, AppEffect, AppTool, APP_CONTRACT_SCHEMA_ID,
    APP_CONTRACT_VERSION,
};
use serde_json::{json, Value};

/// What the declaration states about the app beyond [`AgentCliConfig`].
#[derive(Debug, Clone, Copy)]
pub struct ContractApp<'a> {
    /// The app's bundle and code-signing identifier.
    pub bundle_id: &'a str,
    /// The platforms the app ships on.
    pub platforms: &'a [&'a str],
    /// The licence tier every tool is offered under.
    pub licence: &'a str,
    pub wording: ContractWording<'a>,
}

/// The text of the declaration. `Default` supplies every sentence.
#[derive(Debug, Clone, Copy)]
pub struct ContractWording<'a> {
    pub exit_success: &'a str,
    pub exit_refusal: &'a str,
    pub exit_usage: &'a str,
    /// What the client prints.
    pub output: &'a str,
    /// How a tool's fields are given.
    pub input: &'a str,
    pub dry_run: &'a str,
    /// What a tool needs from the app.
    pub host: &'a str,
    /// Replacement tool summaries as `(tool name, summary)`; other tools keep theirs.
    pub summaries: &'a [(&'a str, &'a str)],
}

impl Default for ContractWording<'_> {
    fn default() -> Self {
        Self {
            exit_success: "success",
            exit_refusal: "refusal",
            exit_usage: "bad usage",
            output: "one JSON document on stdout",
            input: "a tool's fields go in one JSON object from --json or stdin; accounts, search, thread, labels and doctor take command-line arguments",
            dry_run: "--dry-run prints the request and sends nothing",
            host: "every tool except doctor needs the running app and a pairing key",
            summaries: &[],
        }
    }
}

/// The whole contract of the client built from `config`, for the app described by `host_app`.
pub fn contract(config: &AgentCliConfig, host_app: &ContractApp<'_>) -> AppContract {
    let app = config.app.id();
    let wording = &host_app.wording;
    let mut tools = tools();
    for tool in &mut tools {
        tool.licence = host_app.licence.into();
        if let Some((_, summary)) = wording.summaries.iter().find(|(n, _)| *n == tool.name) {
            tool.summary = (*summary).into();
        }
    }
    AppContract {
        contract: format!("{app}-cli"),
        contract_version: APP_CONTRACT_VERSION,
        schema: APP_CONTRACT_SCHEMA_ID.into(),
        app: app.into(),
        app_version: config.version.into(),
        bundle_id: host_app.bundle_id.into(),
        platforms: host_app.platforms.iter().map(|p| (*p).into()).collect(),
        exit_codes: json!({
            "0": wording.exit_success,
            "1": wording.exit_refusal,
            "2": wording.exit_usage,
        }),
        conventions: json!({
            "binary": config.binary_name,
            "output": wording.output,
            "input": wording.input,
            "dry_run": wording.dry_run,
            "host": wording.host,
        }),
        tools,
        obligations: None,
    }
}

fn tools() -> Vec<AppTool> {
    use AppApproval::{InApp, None as NoApproval};
    use AppAvailability::{Approval, Engine, Host};
    use AppEffect::{Destroy, External, Read, Write};

    vec![
        tool(
            "doctor",
            "Print a JSON health report.",
            object(json!({}), &[]),
            (Read, NoApproval, Engine, true),
        ),
        tool(
            "accounts",
            "List the accounts this agent may use.",
            object(json!({}), &[]),
            (Read, NoApproval, Host, true),
        ),
        tool(
            "search",
            "Search threads in one account.",
            object(
                json!({"query": text(), "account": text(), "cursor": text()}),
                &["query"],
            ),
            (Read, NoApproval, Host, true),
        ),
        tool(
            "thread",
            "Read one thread.",
            object(
                json!({"thread_id": text(), "account": text()}),
                &["thread_id", "account"],
            ),
            (Read, NoApproval, Host, true),
        ),
        tool(
            "labels",
            "List an account's labels.",
            object(json!({"account": text()}), &["account"]),
            (Read, NoApproval, Host, true),
        ),
        tool(
            "draft",
            "Create a draft. It never sends.",
            object(
                json!({
                    "account": text(),
                    "to": texts(),
                    "cc": texts(),
                    "bcc": texts(),
                    "subject": text(),
                    "body": text(),
                    "reply_to_thread": text(),
                    "attachments": texts(),
                }),
                &["to", "subject", "body"],
            ),
            (Write, NoApproval, Host, false),
        ),
        tool(
            "send",
            "Ask the user to send a draft this agent made.",
            object(
                json!({"account": text(), "draft_id": text()}),
                &["draft_id"],
            ),
            (External, InApp, Approval, false),
        ),
        tool(
            "forward",
            "Ask the user to forward one message to new recipients.",
            object(
                json!({
                    "account": text(),
                    "message_id": text(),
                    "to": texts(),
                    "cc": texts(),
                    "bcc": texts(),
                    "note": text(),
                }),
                &["message_id", "to"],
            ),
            (External, InApp, Approval, false),
        ),
        tool(
            "delete",
            "Ask the user to move one thread to Trash.",
            object(
                json!({"account": text(), "thread_id": text()}),
                &["thread_id"],
            ),
            (Destroy, InApp, Approval, false),
        ),
        tool(
            "label",
            "Add or remove labels on threads. Give at least one label in add or remove.",
            object(
                json!({
                    "account": text(),
                    "thread_ids": texts(),
                    "add": texts(),
                    "remove": texts(),
                }),
                &["thread_ids"],
            ),
            (Write, NoApproval, Host, true),
        ),
        tool(
            "archive",
            "Archive threads.",
            object(
                json!({"account": text(), "thread_ids": texts()}),
                &["thread_ids"],
            ),
            (Write, NoApproval, Host, true),
        ),
        tool(
            "move",
            "Move threads to one user label, or back to INBOX.",
            object(
                json!({"account": text(), "thread_ids": texts(), "target": text()}),
                &["thread_ids", "target"],
            ),
            (Write, NoApproval, Host, true),
        ),
        tool(
            "attachment",
            "Save one attachment into the export folder and return its path. Give exactly one of attachment_id and index.",
            object(
                json!({
                    "account": text(),
                    "message_id": text(),
                    "attachment_id": text(),
                    "index": {"type": "integer", "minimum": 0, "maximum": 999},
                }),
                &["message_id"],
            ),
            (Write, NoApproval, Host, false),
        ),
        tool(
            "approval",
            "Check a send, forward or delete request.",
            object(json!({"approval_id": text()}), &["approval_id"]),
            (Read, NoApproval, Host, true),
        ),
    ]
}

fn text() -> Value {
    json!({"type": "string"})
}

fn texts() -> Value {
    json!({"type": "array", "items": {"type": "string"}})
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

fn tool(
    name: &str,
    summary: &str,
    input_schema: Value,
    (effect, approval, availability, idempotent): (AppEffect, AppApproval, AppAvailability, bool),
) -> AppTool {
    AppTool {
        name: name.into(),
        summary: summary.into(),
        input_schema,
        output_schema: json!({"type": "object"}),
        events_schema: None,
        effect,
        approval,
        availability,
        // Set by `contract` from the app's declaration.
        licence: String::new(),
        long_running: false,
        idempotent,
        required_scopes: Vec::new(),
        cancellable: None,
        verification: None,
        schema_revision: None,
    }
}
