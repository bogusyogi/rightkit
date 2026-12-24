//! The two file commands of a desktop app's command line (feature `file-commands`): `info` describes a
//! file and answers here, `open` is the running app's work through [`OpenClient`]. Which formats the
//! app opens is the shared format table of `rightkit_docs::files`.

use rightkit_docs::files;
use rightkit_job_queue::{CommandSet, JobError, JobResult, Sink};
use serde_json::{json, Value};

use crate::file_open::{existing_file, OpenClient, OpenError};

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
