use serde_json::Value;

use super::{BudgetError, Store};

/// What the app's budget command is made of.
pub struct Cli<'a> {
    /// The command as the user types it.
    pub name: &'a str,
    pub help: &'a str,
    pub open: &'a dyn Fn() -> Result<Store, BudgetError>,
    /// Refuses when the app has budgets switched off.
    pub require_enabled: &'a dyn Fn() -> Result<(), BudgetError>,
    /// Asks the owner to approve the budget with this id and returns it approved.
    pub approve: &'a dyn Fn(&str) -> Result<Value, BudgetError>,
}

fn arg_error(usage: &str) -> BudgetError {
    BudgetError::new("usage", usage)
}

struct Options {
    positional: Vec<String>,
    amount: Option<String>,
    ttl: Option<i64>,
    report_id: Option<String>,
    limit: Option<usize>,
    final_report: bool,
}

fn parse(args: Vec<String>, name: &str) -> Result<Options, BudgetError> {
    let mut options = Options {
        positional: Vec::new(),
        amount: None,
        ttl: None,
        report_id: None,
        limit: None,
        final_report: false,
    };
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let mut value = |option: &str| {
            iter.next()
                .ok_or_else(|| arg_error(&format!("{option} needs a value")))
        };
        match arg.as_str() {
            "--amount" => options.amount = Some(value("--amount")?),
            "--report-id" => options.report_id = Some(value("--report-id")?),
            "--ttl-seconds" => {
                options.ttl = Some(
                    value("--ttl-seconds")?
                        .parse()
                        .map_err(|_| arg_error("--ttl-seconds needs a whole number"))?,
                );
            }
            "--limit" => {
                options.limit = Some(
                    value("--limit")?
                        .parse()
                        .map_err(|_| arg_error("--limit needs a whole number"))?,
                );
            }
            "--final" => options.final_report = true,
            other if other.starts_with("--") => {
                return Err(arg_error(&format!(
                    "unknown option {other}; try {name} --help"
                )));
            }
            _ => options.positional.push(arg.clone()),
        }
    }
    Ok(options)
}

/// Runs a budget command: `create`, `approve`, `list`, `issue`, `report` or `audit`.
pub fn run(args: Vec<String>, machine: bool, app: &Cli<'_>) -> Result<(), BudgetError> {
    let name = app.name;
    if args.is_empty() || args[0] == "help" || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", app.help);
        return Ok(());
    }
    let mut args = args;
    let command = args.remove(0);
    let options = parse(args, name)?;
    let positional = options.positional.as_slice();
    let stray = |allowed: &[&str]| -> Result<(), BudgetError> {
        let present = [
            ("--amount", options.amount.is_some()),
            ("--ttl-seconds", options.ttl.is_some()),
            ("--report-id", options.report_id.is_some()),
            ("--limit", options.limit.is_some()),
            ("--final", options.final_report),
        ];
        match present
            .iter()
            .find(|(name, set)| *set && !allowed.contains(name))
        {
            Some((option, _)) => Err(arg_error(&format!(
                "{option} does not apply to {name} {command}"
            ))),
            None => Ok(()),
        }
    };
    match command.as_str() {
        "create" => {
            stray(&[])?;
            let [project, amount, currency] = positional else {
                return Err(arg_error(&format!(
                    "usage: {name} create <project> <amount> <currency>"
                )));
            };
            (app.require_enabled)()?;
            let created = (app.open)()?.create(project, amount, currency)?;
            if machine {
                println!("{created}");
            } else {
                println!(
                    "created {} for {}: {} {} (not approved; approve it to issue allowances)",
                    created["id"].as_str().unwrap_or(""),
                    project,
                    created["limit"].as_str().unwrap_or(""),
                    created["currency"].as_str().unwrap_or("")
                );
            }
            Ok(())
        }
        "approve" => {
            stray(&[])?;
            let [id] = positional else {
                return Err(arg_error(&format!("usage: {name} approve <id>")));
            };
            (app.require_enabled)()?;
            let approved = (app.approve)(id)?;
            if machine {
                println!("{approved}");
            } else {
                println!(
                    "approved {} ({} {} for {})",
                    id,
                    approved["limit"].as_str().unwrap_or(""),
                    approved["currency"].as_str().unwrap_or(""),
                    approved["project"].as_str().unwrap_or("")
                );
            }
            Ok(())
        }
        "list" => {
            stray(&[])?;
            if !positional.is_empty() {
                return Err(arg_error(&format!("usage: {name} list")));
            }
            let listing = (app.open)()?.list()?;
            if machine {
                println!("{listing}");
            } else if let Some(rows) = listing["budgets"].as_array() {
                if rows.is_empty() {
                    println!("no budgets");
                }
                for row in rows {
                    let text = |key: &str| row[key].as_str().unwrap_or("").to_string();
                    println!(
                        "{}  {}  {} {}  spent {}  reserved {}  available {}  {}",
                        text("id"),
                        text("project"),
                        text("limit"),
                        text("currency"),
                        text("spent"),
                        text("reserved"),
                        text("available"),
                        if row["approved"] == true {
                            "approved"
                        } else {
                            "not approved"
                        }
                    );
                }
            }
            Ok(())
        }
        "issue" => {
            stray(&["--amount", "--ttl-seconds"])?;
            let [project] = positional else {
                return Err(arg_error(&format!(
                    "usage: {name} issue <project> [--amount X] [--ttl-seconds N]"
                )));
            };
            (app.require_enabled)()?;
            let allowance = (app.open)()?.issue(project, options.amount.as_deref(), options.ttl)?;
            println!("{allowance}");
            Ok(())
        }
        "report" => {
            stray(&["--report-id", "--final"])?;
            let [allowance, spent] = positional else {
                return Err(arg_error(&format!(
                    "usage: {name} report <allowance-id> <spent> --report-id ID [--final]"
                )));
            };
            let Some(report_id) = options.report_id.as_deref() else {
                return Err(BudgetError::new(
                    "bad_report_id",
                    "report needs --report-id: a retry must send the same id, or the spend is counted twice",
                ));
            };
            let result = (app.open)()?.report(allowance, spent, report_id, options.final_report)?;
            println!("{result}");
            Ok(())
        }
        "audit" => {
            stray(&["--limit"])?;
            if positional.len() > 1 {
                return Err(arg_error(&format!(
                    "usage: {name} audit [<budget-id>] [--limit N]"
                )));
            }
            let log = (app.open)()?.audit_log(
                positional.first().map(String::as_str),
                options.limit.unwrap_or(50),
            )?;
            println!("{log}");
            Ok(())
        }
        other => Err(arg_error(&format!(
            "unknown budget command \"{other}\"; try {name} --help"
        ))),
    }
}

/// An engine refusal's code as a budget error code; `approve_refused` for any other.
pub fn engine_code(code: &str) -> &'static str {
    match code {
        "budgets_off" => "budgets_off",
        "unknown_budget" => "unknown_budget",
        "budget_changed" => "budget_changed",
        "seal_unavailable" => "seal_unavailable",
        "storage" => "storage",
        "store_unsupported" => "store_unsupported",
        "approval_pending" => "approval_pending",
        "approval_invalid" => "approval_invalid",
        "approval_busy" => "approval_busy",
        "approval_unavailable" => "approval_unavailable",
        _ => "approve_refused",
    }
}
