//! The two file commands of a desktop app's command line (feature `file-commands`): `info` describes a
//! file and answers here, `open` is the running app's work through [`OpenClient`]. Which formats the
//! app opens is the shared format table of `rightkit_docs::files`.

use std::io::{self, Write};
use std::sync::Arc;

use rightkit_docs::files;
use rightkit_job_queue::{
    run_cli_framed, CommandSet, Dispatcher, Framing, JobError, JobResult, Sink,
};
use serde_json::{json, Value};

use crate::app_contract::AppContract;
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
        args: &[String],
        contract: impl FnOnce() -> Result<AppContract, String>,
        out: &mut dyn Write,
    ) -> io::Result<i32> {
        if let Some(answer) = handle_read_only_entry(args, contract, out) {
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
