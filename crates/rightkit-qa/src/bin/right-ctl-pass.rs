use rightkit_qa::pass_mint::{mint, MintRequest, MAX_DAYS};
use std::process::ExitCode;

const USAGE: &str = "usage: right-ctl-pass mint --app <name>... --days <n>";

struct Parsed {
    apps: Vec<String>,
    days: u32,
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut apps = Vec::new();
    let mut days: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--app" => {
                i += 1;
                let before = apps.len();
                while i < args.len() && !args[i].starts_with("--") {
                    apps.push(args[i].clone());
                    i += 1;
                }
                if apps.len() == before {
                    return Err("--app needs at least one name".into());
                }
            }
            "--days" => {
                let value = args.get(i + 1).ok_or("--days needs a number")?;
                days = Some(
                    value
                        .parse()
                        .map_err(|_| format!("--days must be a whole number, not `{value}`"))?,
                );
                i += 2;
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if apps.is_empty() {
        return Err("--app is required".into());
    }
    let days = days.ok_or("--days is required")?;
    if days == 0 || days > MAX_DAYS {
        return Err(format!("--days must be 1 to {MAX_DAYS}"));
    }
    Ok(Parsed { apps, days })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("mint") => {}
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    let parsed = match parse(&args[1..]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("right-ctl-pass: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match mint(&MintRequest {
        apps: parsed.apps,
        days: parsed.days,
    }) {
        Ok(minted) => {
            println!("owner pass written to {}", minted.dir.display());
            println!("apps: {}", minted.apps.join(", "));
            println!("not_after: {}", minted.not_after);
            println!("record: {}", minted.record);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("right-ctl-pass: {e}");
            ExitCode::from(1)
        }
    }
}
