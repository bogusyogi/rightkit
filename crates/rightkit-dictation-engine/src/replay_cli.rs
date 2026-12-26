//! Standalone CLI: replays the production L1 guardrail chain
//! ([`crate::guardrail_replay::replay_guardrails`]) over a JSONL
//! file of `{input_text, output_text, field_text?}` rows and reports
//! per-row pass/fail with the failing guard's reason.
//!
//! Usage:
//!   `guardrail_replay --input <path> --output <path> [--strict]`
//!
//! Input JSONL row: {"id"?: string, "input_text": string, "output_text": string, "field_text"?: string}
//! Output JSONL row: {"id": string|null, "pass": bool, "reason": string|null, "accepted_text": string|null}
//! Stdout summary: `pass=<n> fail=<n> total=<n>`
//! Exit code: non-zero only when --strict is passed and at least one row failed.

use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::ExitCode;

use crate::guardrail_replay::{replay_guardrails, GuardrailOutcome};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct InputRow {
    #[serde(default)]
    id: Option<String>,
    input_text: String,
    output_text: String,
    #[serde(default)]
    field_text: Option<String>,
}

#[derive(Serialize)]
struct ReportRow {
    id: Option<String>,
    pass: bool,
    reason: Option<String>,
    accepted_text: Option<String>,
}

struct Args {
    input: String,
    output: String,
    strict: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut input = None;
    let mut output = None;
    let mut strict = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--input" => input = Some(args.next().ok_or("--input requires a path")?),
            "--output" => output = Some(args.next().ok_or("--output requires a path")?),
            "--strict" => strict = true,
            other => return Err(format!("unrecognized argument: {other}")),
        }
    }
    Ok(Args {
        input: input.ok_or("missing --input <path>")?,
        output: output.ok_or("missing --output <path>")?,
        strict,
    })
}

/// The whole command line. The host configures its text pipeline first.
pub fn run() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("guardrail_replay: {err}");
            eprintln!("usage: guardrail_replay --input <path> --output <path> [--strict]");
            return ExitCode::FAILURE;
        }
    };

    let infile = match File::open(&args.input) {
        Ok(f) => f,
        Err(err) => {
            eprintln!(
                "guardrail_replay: failed to open --input {}: {err}",
                args.input
            );
            return ExitCode::FAILURE;
        }
    };
    if let (Ok(input), Ok(output)) = (
        std::fs::canonicalize(&args.input),
        std::fs::canonicalize(&args.output),
    ) {
        if input == output {
            eprintln!("guardrail_replay: --input and --output are the same file");
            return ExitCode::FAILURE;
        }
    }
    let outfile = match File::create(&args.output) {
        Ok(f) => f,
        Err(err) => {
            eprintln!(
                "guardrail_replay: failed to create --output {}: {err}",
                args.output
            );
            return ExitCode::FAILURE;
        }
    };
    let mut writer = BufWriter::new(outfile);
    let counts = match replay_rows(BufReader::new(infile), &mut writer) {
        Ok(counts) => counts,
        Err(err) => {
            eprintln!("guardrail_replay: {err}");
            return ExitCode::FAILURE;
        }
    };

    println!(
        "pass={} fail={} total={}",
        counts.pass, counts.fail, counts.total
    );

    if args.strict && counts.fail > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[derive(Default)]
struct Counts {
    pass: u64,
    fail: u64,
    total: u64,
}

fn replay_rows(reader: impl BufRead, writer: &mut impl Write) -> Result<Counts, String> {
    let mut counts = Counts::default();

    for (line_no, line) in reader.lines().enumerate() {
        let line = line.map_err(|err| format!("read error at line {}: {err}", line_no + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: InputRow = serde_json::from_str(trimmed)
            .map_err(|err| format!("malformed JSON at line {}: {err}", line_no + 1))?;
        counts.total += 1;
        let outcome =
            replay_guardrails(&row.input_text, &row.output_text, row.field_text.as_deref());
        let report_row = match outcome {
            GuardrailOutcome::Pass { accepted_text } => {
                counts.pass += 1;
                ReportRow {
                    id: row.id,
                    pass: true,
                    reason: None,
                    accepted_text: Some(accepted_text),
                }
            }
            GuardrailOutcome::Fail { reason } => {
                counts.fail += 1;
                ReportRow {
                    id: row.id,
                    pass: false,
                    reason: Some(reason.to_string()),
                    accepted_text: None,
                }
            }
        };
        let serialized =
            serde_json::to_string(&report_row).map_err(|err| format!("serialize error: {err}"))?;
        writeln!(writer, "{serialized}").map_err(|err| format!("write error: {err}"))?;
    }

    writer
        .flush()
        .map_err(|err| format!("flush error: {err}"))?;
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_are_skipped_and_a_malformed_row_is_named() {
        let mut out = Vec::new();
        let counts = replay_rows("\n  \n".as_bytes(), &mut out).expect("no rows");
        assert_eq!(counts.total, 0);
        assert!(out.is_empty());
        let error = replay_rows("\n{".as_bytes(), &mut out)
            .err()
            .expect("malformed");
        assert!(error.starts_with("malformed JSON at line 2: "), "{error}");
    }
}
