//! Command-line verbs over this crate (`procs`, `monitor`, `gpu-temperature`), the status answer
//! and the process rows of a read-only worker.

use rightkit_app_cli::args::{CliFailure, require_empty, take_flag, take_option};
use serde_json::{Value, json};

use crate::ProcessInfo;

/// The `gpu-temperature` verb: prints until its input closes and returns the exit code.
pub fn gpu_temperature(mut arguments: Vec<String>) -> Result<i32, CliFailure> {
    let every = match take_option(&mut arguments, "--every")? {
        Some(text) => text
            .parse::<u64>()
            .map_err(|_| "--every takes a whole number of seconds".to_string())?,
        None => 3,
    };
    require_empty(&arguments)?;
    let every = std::time::Duration::from_secs(every.clamp(1, 60));
    Ok(crate::gpu_temp::watch(every))
}

/// The `procs` verb's answer.
pub fn processes(mut arguments: Vec<String>) -> Result<Value, CliFailure> {
    let sort = take_option(&mut arguments, "--sort")?.unwrap_or_else(|| "ram".into());
    let groups = take_flag(&mut arguments, "--groups");
    require_empty(&arguments)?;
    let mut procs = if sort == "gpu" {
        crate::procs_gpu_settled()
    } else {
        crate::procs()
    };
    match sort.as_str() {
        "ram" => procs.sort_by_key(|p| std::cmp::Reverse(p.memory.value)),
        "cpu" => procs.sort_by(|a, b| b.cpu_usage_percent.total_cmp(&a.cpu_usage_percent)),
        "gpu" => procs.sort_by(|a, b| {
            let g = |p: &ProcessInfo| p.gpu_usage_percent.value.unwrap_or(-1.0);
            g(b).total_cmp(&g(a))
        }),
        _ => return Err("sort must be cpu, ram or gpu".into()),
    }
    let mut value = json!({"processes":procs,"grouping":"individual_processes","gpu":{"capability":if cfg!(windows) {"available"} else {"unavailable"}},"actions_enabled":false});
    if groups {
        value["process_groups"] = json!(crate::processes::group(&procs));
        value["procs_schema"] = json!(2);
    }
    Ok(value)
}

/// The `monitor` verb's answer.
pub fn monitor(arguments: Vec<String>) -> Result<Value, CliFailure> {
    require_empty(&arguments)?;
    let extended = crate::monitor::sample_extended_gpu_settled();
    let value = json!({
        "schema_version": 1,
        "extended": extended,
        "modules": {"monitor": extended},
        "actions_enabled": false,
    });
    Ok(value)
}

/// The status answer before the app adds what its saved files say.
pub fn status() -> Value {
    json!({"schema_version":1,"system":crate::system_status(),"snapshots":{"capability":"unavailable","reason":"snapshot provider pending"},"purgeable_bytes":null})
}

/// The wire arguments of a worker's process request.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessArgs {
    #[serde(default)]
    pub grouped: bool,
}

/// A worker's status request takes no arguments. The error is an argument error.
pub fn check_status_arguments(params: &Value) -> Result<(), String> {
    match params {
        Value::Null => Ok(()),
        Value::Object(map) if map.is_empty() => Ok(()),
        _ => Err("status takes no arguments".into()),
    }
}

/// A worker's status data.
pub fn status_data(schema_version: u32) -> Result<Value, String> {
    let status = serde_json::to_value(crate::system_status())
        .map_err(|e| format!("serialize status: {e}"))?;
    Ok(json!({"schema_version": schema_version, "system": status}))
}

/// A worker's process rows, answered with as many as the reply can hold.
pub struct ProcessAnswer {
    grouped: bool,
    rows: Vec<ProcessInfo>,
    total: usize,
}

impl ProcessAnswer {
    /// Reads the arguments, then samples at most `max_rows` rows. The error is an argument error.
    pub fn sample(params: &Value, max_rows: usize) -> Result<Self, String> {
        let args: ProcessArgs = match params {
            Value::Null => ProcessArgs::default(),
            other => serde_json::from_value(other.clone())
                .map_err(|e| format!("processes arguments: {e}"))?,
        };
        let mut rows = crate::procs();
        let total = rows.len();
        rows.truncate(max_rows);
        Ok(Self {
            grouped: args.grouped,
            rows,
            total,
        })
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The data with the first `keep` rows and whether any are left out. `keep` only shrinks.
    pub fn answer(&mut self, schema_version: u32, keep: usize) -> Result<(Value, bool), String> {
        self.rows.truncate(keep);
        let rows = &self.rows;
        let omitted = self.total - rows.len();
        let mut data = json!({
            "schema_version": schema_version,
            "processes": serde_json::to_value(rows)
                .map_err(|e| format!("serialize processes: {e}"))?,
            "omitted": omitted,
        });
        if self.grouped {
            data["groups"] = serde_json::to_value(crate::processes::group(rows))
                .map_err(|e| format!("serialize groups: {e}"))?;
        }
        Ok((data, omitted > 0))
    }
}
