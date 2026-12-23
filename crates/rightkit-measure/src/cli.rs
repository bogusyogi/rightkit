//! The `measure` command over this crate's stores. The host names the command, its subsystems,
//! its settings and how to ask its engine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::Window;
use crate::report::{self, Budget, Subsystems};
use crate::runs;

pub trait Host {
    /// The words the command is typed as, such as `app measure`.
    fn command(&self) -> &str;
    /// The host's state directory.
    fn state(&self) -> Result<PathBuf, String>;
    fn subsystems(&self) -> &Subsystems;
    fn budget(&self) -> Budget<'static>;
    /// The settings in effect, as the host published them.
    fn published(&self, state: &Path) -> BTreeMap<String, Value>;
    /// The knobs, of one subsystem when `only` names it.
    fn knob_rows(&self, only: Option<&str>) -> Result<Vec<Value>, (String, u8)>;
    fn engine(&self, method: &str) -> Result<Value, (String, u8)>;
}

fn help(command: &str) -> String {
    [
        "[--since 15m|24h|7d|<ISO>] [--until …] [--sub engine,chat,…] [--metric cpu,fp,wr,wk,net,lat,err] [--json]",
        "show <subsystem> [--since …] [--until …] [--json]",
        "live [--json]",
        "knobs [<subsystem>] [--json]",
        "compare --a <since>..<until>|<run-id> --b <since>..<until>|<run-id> [--sub …] [--json]",
        "run start --label <text> [--scenario <name>] [--duration 24h] | run stop | run list | run report <id> [--sub <subsystem>] [--json]",
        "self [--since …] [--json]",
        "export --since … [--until …] --out <file>",
    ]
    .map(|line| format!("{command} {line}"))
    .join("\n")
}

const METRICS: &[(&str, &[&str])] = &[
    ("cpu", &["cpuMeanPercent", "cpuP95Percent"]),
    ("fp", &["footprintMb", "footprintMbPerHour", "heapMb"]),
    ("wr", &["writeMbPerHour"]),
    ("wk", &["wakeupsPerSecond"]),
    ("net", &["networkBytes"]),
    ("lat", &["worstP95"]),
    ("err", &["requests", "errors"]),
];

type Outcome = Result<String, (String, u8)>;

fn bad(message: impl Into<String>) -> (String, u8) {
    (message.into(), 2)
}

fn folder(host: &dyn Host) -> Result<PathBuf, (String, u8)> {
    host.state().map(|state| crate::folder(&state)).map_err(bad)
}

fn state(host: &dyn Host) -> Result<PathBuf, (String, u8)> {
    host.state().map_err(bad)
}
fn option(arguments: &mut Vec<String>, flag: &str) -> Result<Option<String>, (String, u8)> {
    let Some(index) = arguments.iter().position(|argument| argument == flag) else {
        return Ok(None);
    };
    arguments.remove(index);
    if index >= arguments.len() {
        return Err(bad(format!("{flag} requires a value")));
    }
    Ok(Some(arguments.remove(index)))
}

fn moment(text: &str) -> Result<u64, (String, u8)> {
    runs::moment(text, crate::now_ms()).ok_or_else(|| {
        bad(format!(
            "{text} is not 15m, 24h, 7d, now or an ISO 8601 time"
        ))
    })
}

fn range(arguments: &mut Vec<String>) -> Result<(u64, u64), (String, u8)> {
    let since = moment(option(arguments, "--since")?.as_deref().unwrap_or("24h"))?;
    let until = moment(option(arguments, "--until")?.as_deref().unwrap_or("now"))?;
    if until <= since {
        return Err(bad("--until must be later than --since"));
    }
    Ok((since, until))
}

fn read(host: &dyn Host, since: u64, until: u64) -> Result<Vec<Window>, (String, u8)> {
    report::windows(&folder(host)?, since, until).map_err(|error| bad(error.to_string()))
}

fn subsystems(host: &dyn Host, list: Option<String>) -> Result<Option<Vec<String>>, (String, u8)> {
    let Some(list) = list else {
        return Ok(None);
    };
    list.split(',')
        .map(|name| {
            host.subsystems()
                .knows(name)
                .then(|| name.to_string())
                .ok_or_else(|| bad(format!("unknown subsystem {name}")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn rows(host: &dyn Host, windows: &[Window], only: Option<&[String]>) -> Vec<Value> {
    report::table(windows, host.subsystems())
        .into_iter()
        .filter(|row| {
            only.is_none_or(|only| only.iter().any(|name| row["subsystem"] == name.as_str()))
        })
        .collect()
}

fn print(value: &Value, machine: bool) -> Outcome {
    if machine {
        Ok(value.to_string())
    } else {
        serde_json::to_string_pretty(value).map_err(|error| bad(error.to_string()))
    }
}

fn cell(value: &Value) -> String {
    match value {
        Value::Null => "-".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn table(host: &dyn Host, arguments: &mut Vec<String>, machine: bool) -> Outcome {
    let (since, until) = range(arguments)?;
    let only = subsystems(host, option(arguments, "--sub")?)?;
    let metrics = option(arguments, "--metric")?;
    done(arguments)?;
    let mut columns: Vec<&str> = Vec::new();
    match &metrics {
        Some(list) => {
            for name in list.split(',') {
                let (_, fields) = METRICS
                    .iter()
                    .find(|(metric, _)| *metric == name)
                    .ok_or_else(|| bad(format!("unknown metric {name}")))?;
                columns.extend_from_slice(fields);
            }
        }
        None => columns.extend(
            METRICS
                .iter()
                .flat_map(|(_, fields)| fields.iter().copied()),
        ),
    }
    let windows = read(host, since, until)?;
    let covered: u64 = windows.iter().map(|window| window.w).sum();
    let found: Vec<Value> = rows(host, &windows, only.as_deref())
        .into_iter()
        .map(|row| {
            let mut kept = Map::new();
            kept.insert("subsystem".into(), row["subsystem"].clone());
            for column in &columns {
                kept.insert((*column).to_string(), row[*column].clone());
            }
            Value::Object(kept)
        })
        .collect();
    if machine {
        return Ok(
            json!({ "since": since, "until": until, "coveredSeconds": covered, "rows": found })
                .to_string(),
        );
    }
    if found.is_empty() {
        return Ok("Nothing was measured in this range.".to_string());
    }
    let mut out = format!("{covered} seconds measured. A dash is a figure that was not read.\n");
    out.push_str(&format!("subsystem\t{}", columns.join("\t")));
    for row in &found {
        let cells: Vec<String> = columns
            .iter()
            .map(|column| match &row[*column] {
                Value::Object(worst) => format!(
                    "{} {}",
                    worst.get("method").map_or_else(String::new, cell),
                    worst.get("latency").map_or_else(String::new, cell)
                ),
                other => cell(other),
            })
            .collect();
        out.push_str(&format!(
            "\n{}\t{}",
            cell(&row["subsystem"]),
            cells.join("\t")
        ));
    }
    Ok(out)
}

fn done(arguments: &[String]) -> Result<(), (String, u8)> {
    if arguments.is_empty() {
        Ok(())
    } else {
        Err(bad(format!(
            "unexpected arguments: {}",
            arguments.join(" ")
        )))
    }
}
fn show(host: &dyn Host, arguments: &mut Vec<String>, machine: bool) -> Outcome {
    let (since, until) = range(arguments)?;
    let [name] = arguments.as_slice() else {
        return Err(bad("show needs one subsystem"));
    };
    if !host.subsystems().knows(name) {
        return Err(bad(format!("unknown subsystem {name}")));
    }
    let mut value = report::show(&read(host, since, until)?, host.subsystems(), name);
    value["knobs"] = Value::Array(host.knob_rows(Some(name))?);
    print(&value, machine)
}

fn runs_file(host: &dyn Host) -> Result<Vec<Value>, (String, u8)> {
    crate::read::<Value>(&crate::runs_store(&folder(host)?)).map_err(|error| bad(error.to_string()))
}

fn mark(host: &dyn Host, record: &Value) -> Result<(), (String, u8)> {
    crate::append(&crate::runs_store(&folder(host)?), record)
        .map_err(|error| bad(error.to_string()))
}

fn runs(host: &dyn Host) -> Result<Vec<Value>, (String, u8)> {
    Ok(runs::list(&runs_file(host)?, crate::now_ms()))
}

fn bounds(host: &dyn Host, id: &str) -> Result<(u64, u64), (String, u8)> {
    if let Some((since, until)) = id.split_once("..") {
        return Ok((moment(since)?, moment(until)?));
    }
    let run = runs(host)?
        .into_iter()
        .find(|run| run["id"] == id)
        .ok_or_else(|| bad(format!("no run {id}")))?;
    Ok((
        run["ts"].as_u64().unwrap_or(0),
        run["end"].as_u64().unwrap_or_else(crate::now_ms),
    ))
}

fn knobs_at(host: &dyn Host, at: u64) -> Result<BTreeMap<String, Value>, (String, u8)> {
    let published = host.published(&state(host)?);
    Ok(runs::knobs_at(published, &runs_file(host)?, at))
}

fn compare(host: &dyn Host, arguments: &mut Vec<String>, machine: bool) -> Outcome {
    let a = option(arguments, "--a")?.ok_or_else(|| bad("compare needs --a"))?;
    let b = option(arguments, "--b")?.ok_or_else(|| bad("compare needs --b"))?;
    let only = subsystems(host, option(arguments, "--sub")?)?;
    done(arguments)?;
    let (a_since, a_until) = bounds(host, &a)?;
    let (b_since, b_until) = bounds(host, &b)?;
    let first = rows(host, &read(host, a_since, a_until)?, only.as_deref());
    let second = rows(host, &read(host, b_since, b_until)?, only.as_deref());
    let deltas = runs::deltas(&first, &second);
    let before = knobs_at(host, a_since)?;
    let after = knobs_at(host, b_since)?;
    let changed = runs::knob_changes(&before, &after);
    print(
        &json!({ "a": first, "b": second, "change": deltas, "knobsChanged": changed }),
        machine,
    )
}

fn run_command(host: &dyn Host, arguments: &mut Vec<String>, machine: bool) -> Outcome {
    if arguments.is_empty() {
        return Err(bad("run needs start, stop, list or report"));
    }
    match arguments.remove(0).as_str() {
        "start" => {
            let label = option(arguments, "--label")?.ok_or_else(|| bad("start needs --label"))?;
            let scenario = option(arguments, "--scenario")?;
            let duration = option(arguments, "--duration")?
                .map(|text| {
                    runs::span(&text).ok_or_else(|| bad("--duration is like 30m, 24h or 7d"))
                })
                .transpose()?;
            done(arguments)?;
            host.engine("doctor")?;
            let now = crate::now_ms();
            let id = format!("r{}", now / 1000);
            mark(
                host,
                &json!({
                    "kind": "start",
                    "id": id,
                    "ts": now,
                    "label": label,
                    "scenario": scenario,
                    "durationMs": duration,
                    "build": crate::build(),
                    "knobs": host.published(&state(host)?),
                }),
            )?;
            print(&json!({ "status": "started", "id": id }), machine)
        }
        "stop" => {
            done(arguments)?;
            host.engine("doctor")?;
            let id = runs(host)?
                .into_iter()
                .rev()
                .find(|run| run["end"].is_null())
                .map(|run| run["id"].clone())
                .ok_or_else(|| bad("no run is open"))?;
            mark(
                host,
                &json!({ "kind": "stop", "id": id, "ts": crate::now_ms() }),
            )?;
            print(&json!({ "status": "stopped", "id": id }), machine)
        }
        "list" => {
            done(arguments)?;
            print(&json!({ "runs": runs(host)? }), machine)
        }
        "report" => {
            let only = option(arguments, "--sub")?;
            if let Some(name) = only.as_deref()
                && !host.subsystems().knows(name)
            {
                return Err(bad(format!("unknown subsystem {name}")));
            }
            let [id] = arguments.as_slice() else {
                return Err(bad("report needs one run id"));
            };
            let (since, until) = bounds(host, id)?;
            let mut value = report::soak(
                &read(host, since, until)?,
                since,
                until,
                only.as_deref(),
                host.subsystems(),
                host.budget(),
            );
            value["id"] = json!(id);
            print(&value, machine)
        }
        other => Err(bad(format!("unknown run command {other}"))),
    }
}

/// The text to print. A failure is a message and an exit code.
pub fn run(host: &dyn Host, mut arguments: Vec<String>, machine: bool) -> Outcome {
    if arguments
        .iter()
        .any(|argument| ["--help", "-h", "help"].contains(&argument.as_str()))
    {
        return Ok(help(host.command()));
    }
    let verb = match arguments.first() {
        Some(first) if !first.starts_with('-') => arguments.remove(0),
        _ => return table(host, &mut arguments, machine),
    };
    match verb.as_str() {
        "show" => show(host, &mut arguments, machine),
        "live" => {
            done(&arguments)?;
            print(&host.engine("measure.live")?, machine)
        }
        "knobs" => {
            if arguments.len() > 1 {
                return Err(bad("knobs takes one subsystem at most"));
            }
            let only = subsystems(host, arguments.pop())?;
            let name = only.as_deref().and_then(<[String]>::first);
            print(
                &json!({ "knobs": host.knob_rows(name.map(String::as_str))? }),
                machine,
            )
        }
        "compare" => compare(host, &mut arguments, machine),
        "run" => run_command(host, &mut arguments, machine),
        "self" => {
            let (since, until) = range(&mut arguments)?;
            done(&arguments)?;
            print(&report::own(&read(host, since, until)?), machine)
        }
        "export" => {
            let out = option(&mut arguments, "--out")?.ok_or_else(|| bad("export needs --out"))?;
            let (since, until) = range(&mut arguments)?;
            done(&arguments)?;
            let windows = read(host, since, until)?;
            let mut text = String::new();
            for window in &windows {
                text.push_str(
                    &serde_json::to_string(window).map_err(|error| bad(error.to_string()))?,
                );
                text.push('\n');
            }
            std::fs::write(Path::new(&out), text).map_err(|error| bad(error.to_string()))?;
            print(&json!({ "records": windows.len(), "out": out }), machine)
        }
        other => Err(bad(format!("unknown measure command {other}"))),
    }
}
