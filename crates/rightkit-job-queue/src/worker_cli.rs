//! The `worker` verb over [`crate::read_worker`]: `serve`, `request` and the child that runs one
//! operation.

use std::path::PathBuf;

use rightkit_app_cli::args::{require_empty, take_flag, take_number, take_option, CliFailure};
use rightkit_app_cli::paths::resolve_path;
use serde_json::{json, Value};

use crate::read_worker::{self, Limits, Operations, ReadWorker, Reply, WorkerNames};
use crate::JobError;

impl From<JobError> for CliFailure {
    fn from(error: JobError) -> Self {
        Self {
            body: Some(json!({"error": error.message, "code": error.code})),
            exit: 2,
        }
    }
}

/// Takes the scan limit options out of the arguments and answers the depth and entry limits.
type ScanLimits<'a> = &'a dyn Fn(&mut Vec<String>) -> Result<(usize, usize), String>;

/// What the app supplies to the `worker` verb.
pub struct WorkerCli<'a> {
    pub names: WorkerNames,
    pub operations: &'a dyn Fn() -> Operations,
    /// The subcommand under which the worker's child runs one operation.
    pub exec_op_subcommand: &'a str,
    /// Takes the scan limit options of `request scan`.
    pub scan_limits: ScanLimits<'a>,
    /// The depth and entry limits of a request that names none.
    pub default_scan_limits: (usize, usize),
    /// Prints the answer of `request`.
    pub emit: &'a dyn Fn(Value),
}

/// What a `request` answer's data holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Status,
    Processes,
    Scan,
    Other,
}

/// A `request` answer read back, for a host that words it for a person.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer<'a> {
    Data {
        /// Whether some lists omit entries, when the answer says.
        truncated: Option<bool>,
        data: &'a Value,
        shape: Shape,
    },
    Refused {
        code: &'a Value,
        message: &'a Value,
    },
    Unrecognized,
}

pub fn answer(value: &Value) -> Answer<'_> {
    match value["status"].as_str() {
        Some("ok") => {
            let data = &value["data"];
            let shape = if data["system"].is_object() {
                Shape::Status
            } else if data["processes"].is_array() {
                Shape::Processes
            } else if data["snapshot"].is_object() {
                Shape::Scan
            } else {
                Shape::Other
            };
            Answer::Data {
                truncated: value["truncated"].as_bool(),
                data,
                shape,
            }
        }
        Some("error") => Answer::Refused {
            code: &value["error"]["code"],
            message: &value["error"]["message"],
        },
        _ => Answer::Unrecognized,
    }
}

pub fn run(app: &WorkerCli<'_>, mut arguments: Vec<String>) -> Result<(), CliFailure> {
    if arguments.is_empty() {
        return Err("worker requires serve or request".into());
    }
    let sub = arguments.remove(0);
    let suite_root = take_option(&mut arguments, "--suite-root")?.map(PathBuf::from);
    match sub.as_str() {
        "serve" => {
            let idle = take_option(&mut arguments, "--idle-seconds")?;
            require_empty(&arguments)?;
            let mut limits = Limits::default();
            if let Some(idle) = idle {
                let seconds: u64 = idle
                    .parse()
                    .map_err(|_| "invalid --idle-seconds".to_string())?;
                if !(1..=600).contains(&seconds) {
                    return Err("--idle-seconds must be 1–600".into());
                }
                limits.idle_exit = std::time::Duration::from_secs(seconds);
            }
            let suite = read_worker::suite(suite_root.as_deref())?;
            let worker = ReadWorker::bounded(
                app.names,
                limits,
                (app.operations)(),
                std::env::current_exe().map_err(|e| e.to_string())?,
            );
            let exit = read_worker::serve(&suite, worker)?;
            eprintln!("{}", json!({"event":"worker_exit","reason":exit}));
            Ok(())
        }
        "request" => {
            let (max_depth, max_entries) = if arguments.first().map(String::as_str) == Some("scan")
            {
                (app.scan_limits)(&mut arguments)?
            } else {
                app.default_scan_limits
            };
            let groups = take_flag(&mut arguments, "--groups");
            if arguments.is_empty() {
                return Err("worker request requires status, procs or scan".into());
            }
            let op = arguments.remove(0);
            let (op, args) = match op.as_str() {
                "status" => {
                    require_empty(&arguments)?;
                    ("status", json!({}))
                }
                "procs" => {
                    require_empty(&arguments)?;
                    ("processes", json!({"grouped": groups}))
                }
                "scan" => {
                    if arguments.is_empty() {
                        return Err("scan requires explicit paths".into());
                    }
                    if arguments.iter().any(|p| p.starts_with('-')) {
                        return Err("unknown scan option".into());
                    }
                    let roots = arguments
                        .iter()
                        .map(|path| resolve_path(path))
                        .collect::<Result<Vec<_>, _>>()?;
                    (
                        "scan",
                        json!({"roots":roots,"max_depth":max_depth,"max_entries":max_entries}),
                    )
                }
                other => return Err(format!("unknown worker request: {other}").into()),
            };
            if groups && op != "processes" {
                return Err("--groups applies only to procs".into());
            }
            let suite = read_worker::suite(suite_root.as_deref())?;
            let (value, failed) =
                match read_worker::request(&app.names, &suite, op, args, &Limits::default())? {
                    Reply::Result(result) => (
                        json!({
                            "status": "ok",
                            "data": result["data"],
                            "truncated": result["truncated"],
                        }),
                        false,
                    ),
                    Reply::Error(error) => (
                        json!({
                            "status": "error",
                            "error": {"code": error.code, "message": error.message},
                        }),
                        true,
                    ),
                };
            (app.emit)(value);
            if failed {
                return Err(CliFailure {
                    body: None,
                    exit: 1,
                });
            }
            Ok(())
        }
        s if s == app.exec_op_subcommand => {
            let mut limits = Limits::default();
            limits.max_response_bytes = take_number(
                &mut arguments,
                "--max-response-bytes",
                limits.max_response_bytes,
            )?;
            let worker = ReadWorker::new(app.names, limits, (app.operations)());
            match read_worker::exec_op(worker, arguments) {
                0 => Ok(()),
                code => Err(CliFailure {
                    body: None,
                    exit: code,
                }),
            }
        }
        _ => Err(format!("unknown worker command: {sub}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_by_its_status_and_the_shape_of_its_data() {
        for (data, shape) in [
            (json!({"system": {}, "processes": []}), Shape::Status),
            (json!({"processes": []}), Shape::Processes),
            (json!({"snapshot": {}}), Shape::Scan),
            (json!(1), Shape::Other),
        ] {
            let value = json!({"status": "ok", "truncated": false, "data": data});
            let Answer::Data {
                truncated,
                shape: read,
                ..
            } = answer(&value)
            else {
                panic!("not data: {value}");
            };
            assert_eq!((truncated, read), (Some(false), shape));
        }
        assert_eq!(answer(&json!({"status": "odd"})), Answer::Unrecognized);
    }
}
