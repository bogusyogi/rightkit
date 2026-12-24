//! The two file commands of a desktop app's command line (feature `file-commands`): `info` describes a
//! file and answers here, `open` is the running app's work through [`OpenClient`]. Which formats the
//! app opens is the shared format table of `rightkit_docs::files`. The published contract of that
//! command line is built here too, from the app's [`CliDeclaration`].

use std::io::{self, Write};
use std::sync::Arc;

use rightkit_docs::files;
use rightkit_job_queue::{
    run_cli_framed, CommandSet, Dispatcher, Framing, JobError, JobResult, Sink,
};
use serde_json::{json, Value};

use crate::app_contract::{
    AppApproval, AppAvailability, AppContract, AppEffect, AppTool, APP_CONTRACT_SCHEMA_ID,
    APP_CONTRACT_VERSION,
};
use crate::contract_entry::handle_read_only_entry;
use crate::file_open::{existing_file, OpenClient, OpenError};

/// One bounded JSON line, the framing every suite helper speaks. A refusal exits 2 and a result
/// nobody knows exits 3.
const FRAMING: Framing<'static> = Framing {
    limit: 1024 * 1024,
    refusal_codes: &[
        "bad_input",
        "not_found",
        "not_a_file",
        "unsupported",
        "locked",
    ],
    unknown_codes: &["unreachable", "unknown"],
};

/// The `info` and `open` commands, both taking the file as `path`.
#[derive(Debug, Clone, Copy)]
pub struct FileCommands {
    /// The app's service and the names and words the client uses. Its wording also answers the
    /// check of the named file.
    pub open: OpenClient<'static>,
    /// The app executable beside the command line off macOS.
    pub exe_name: &'static str,
}

impl CommandSet for FileCommands {
    fn methods(&self) -> Vec<String> {
        vec!["info".into(), "open".into()]
    }

    fn call(&self, method: &str, params: &Value, _dry: bool, _emit: &Sink) -> JobResult<Value> {
        let path = existing_file(params["path"].as_str(), &self.open.wording).map_err(job_error)?;
        match method {
            "info" => describe(&path),
            _ => self
                .open
                .open(&path, self.exe_name, files::is_openable_format)
                .map_err(job_error),
        }
    }
}

/// The names of one app's command line.
#[derive(Debug, Clone, Copy)]
pub struct CliNames {
    /// The program, `<app>-cli`.
    pub program: &'static str,
    pub version: &'static str,
    /// The product name `open`'s usage line shows.
    pub product: &'static str,
}

/// What only the app can say in the contract of its command line: who it is and its words for the
/// three tools. Their schemas and effects, the exit codes and the output form are these commands'.
#[derive(Debug, Clone, Copy)]
pub struct CliDeclaration {
    /// The app's short name; the contract is valid when the program is `<app>-cli`.
    pub app: &'static str,
    pub bundle_id: &'static str,
    pub platforms: &'static [&'static str],
    pub contract_summary: &'static str,
    pub info_summary: &'static str,
    pub open_summary: &'static str,
}

impl CliDeclaration {
    /// The declaration `contract [--json]` prints.
    pub fn contract(self, names: CliNames) -> AppContract {
        let text = json!({ "type": "string" });
        let integer = json!({ "type": "integer" });
        let boolean = json!({ "type": "boolean" });
        let object = json!({ "type": "object" });
        let file = json!({
            "type": "object",
            "properties": { "path": { "type": "string", "description": "path of an existing file" } },
            "required": ["path"]
        });
        AppContract {
            contract: names.program.into(),
            contract_version: APP_CONTRACT_VERSION,
            schema: APP_CONTRACT_SCHEMA_ID.into(),
            app: self.app.into(),
            app_version: names.version.into(),
            bundle_id: self.bundle_id.into(),
            platforms: self.platforms.iter().map(|&name| name.into()).collect(),
            exit_codes: json!({
                "0": "done",
                "1": "state not reached",
                "2": "refused or bad usage",
                "3": "no result known"
            }),
            conventions: json!({
                "output": "one JSON value on stdout",
                "errors": "{\"error\":{\"code\",\"message\"}}"
            }),
            tools: vec![
                tool(
                    "contract",
                    self.contract_summary,
                    (object.clone(), object),
                    AppEffect::Read,
                    AppAvailability::Engine,
                ),
                tool(
                    "info",
                    self.info_summary,
                    (
                        file.clone(),
                        json!({
                            "type": "object",
                            "properties": {
                                "path": text,
                                "format": text,
                                "opens": boolean,
                                "size": integer,
                                "modified_ms": integer
                            },
                            "required": ["path", "format", "opens", "size", "modified_ms"]
                        }),
                    ),
                    AppEffect::Read,
                    AppAvailability::Engine,
                ),
                tool(
                    "open",
                    self.open_summary,
                    (
                        file,
                        json!({
                            "type": "object",
                            "properties": { "accepted": boolean },
                            "required": ["accepted"]
                        }),
                    ),
                    AppEffect::Write,
                    AppAvailability::Host,
                ),
            ],
            obligations: None,
        }
    }
}

/// A tool of this command line: free, repeatable and asking for no approval.
fn tool(
    name: &str,
    summary: &str,
    schemas: (Value, Value),
    effect: AppEffect,
    availability: AppAvailability,
) -> AppTool {
    AppTool {
        name: name.into(),
        summary: summary.into(),
        input_schema: schemas.0,
        output_schema: schemas.1,
        events_schema: None,
        effect,
        approval: AppApproval::None,
        availability,
        licence: "free".into(),
        long_running: false,
        idempotent: true,
        required_scopes: Vec::new(),
        cancellable: None,
        verification: None,
        schema_revision: None,
    }
}

impl FileCommands {
    /// The dispatcher serving `info` and `open` and nothing else.
    pub fn dispatcher(self, names: CliNames) -> Dispatcher {
        Dispatcher::new(names.program, names.version)
            .without_builtin("ping")
            .without_builtin("doctor")
            .without_builtin("shutdown")
            .with_cli_target("open", "path")
            .with_cli_target("info", "path")
            .with_method_meta(
                "open",
                json!(format!("<file>  open a file in {}", names.product)),
            )
            .with_method_meta(
                "info",
                json!("<file>  format, size and modified time of a file"),
            )
            .with(Arc::new(self))
    }

    /// The whole command line: `contract [--json]`, `info <file>` and `open <file>`. Returns the
    /// exit code: 0 done, 1 state not reached, 2 refused or bad usage, 3 no result known.
    pub fn run_cli(
        self,
        names: CliNames,
        declaration: CliDeclaration,
        args: &[String],
        out: &mut dyn Write,
    ) -> io::Result<i32> {
        if let Some(answer) = handle_read_only_entry(args, || Ok(declaration.contract(names)), out)
        {
            return answer;
        }
        run_cli_framed(
            &self.dispatcher(names),
            args.iter().cloned(),
            &mut io::stdin(),
            out,
            &mut io::stderr(),
            &FRAMING,
        )
    }
}

fn job_error(error: OpenError) -> JobError {
    JobError::new(error.code, error.message)
}

/// `{path, format, opens, size, modified_ms}` of the file at `path`.
fn describe(path: &str) -> JobResult<Value> {
    let print = files::fingerprint(path).map_err(|error| JobError::new("not_found", error))?;
    Ok(json!({
        "path": path,
        "format": files::format_of(path),
        "opens": files::is_openable_format(path),
        "size": print.size,
        "modified_ms": print.mtime_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_open::Wording;
    use std::time::Duration;

    const COMMANDS: FileCommands = FileCommands {
        open: OpenClient {
            service: "control-app",
            caller: "app-cli",
            app_refusals: &[],
            start_wait: Duration::ZERO,
            retry_every: Duration::ZERO,
            wording: Wording {
                name_one_file: "",
                file_missing: "",
                not_a_file: "",
                not_unicode: "",
                unsupported: "",
                app_not_found: "",
                app_not_started: "",
            },
        },
        exe_name: "app",
    };
    const NAMES: CliNames = CliNames {
        program: "app-cli",
        version: "1.0.0",
        product: "App",
    };
    const DECLARATION: CliDeclaration = CliDeclaration {
        app: "app",
        bundle_id: "app.example",
        platforms: &["macos"],
        contract_summary: "list",
        info_summary: "describe",
        open_summary: "open",
    };

    #[test]
    fn the_contract_is_valid_and_lists_exactly_the_tools_the_program_serves() {
        let contract = DECLARATION.contract(NAMES);
        contract.validate().unwrap();
        let mut listed: Vec<String> = contract
            .tools
            .into_iter()
            .map(|tool| tool.name)
            .filter(|name| name != "contract")
            .collect();
        listed.sort();
        let mut served = COMMANDS.dispatcher(NAMES).methods();
        served.sort();
        assert_eq!(listed, served);
    }
}
