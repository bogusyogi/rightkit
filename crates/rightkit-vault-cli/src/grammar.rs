//! The argument grammar of a vault command line (feature `client`), read into what to do. No I/O and no vault.
//! The program names its reference scheme and which commands it offers.

use std::path::PathBuf;

use crate::completions::{Command, Shell};
use crate::reference::Reference;
use rightkit_password_vault::PasswordOptions;

/// One parsed command line.
pub enum Invocation {
    Status,
    Lock,
    List {
        query: Option<String>,
    },
    Match {
        target: String,
    },
    Generate {
        options: PasswordOptions,
    },
    /// Print one field (`totp` is the field `totp`).
    Read {
        reference: Reference,
    },
    /// Run a program with a profile's settings in its environment.
    Run {
        profile: Option<PathBuf>,
        program: String,
        args: Vec<String>,
    },
    /// Fill a template.
    Inject {
        template: PathBuf,
        out: Option<PathBuf>,
        overwrite: bool,
    },
    Completions {
        shell: Shell,
    },
}

/// Parses the words after the program name. `None` for a command that is unknown or not in `commands`, an
/// unknown or repeated flag, or a missing or malformed value. References are `scheme://item/field`.
pub fn parse(args: &[String], scheme: &str, commands: &[Command]) -> Option<Invocation> {
    let (name, rest) = args.split_first()?;
    if !commands.iter().any(|command| command.name == name) {
        return None;
    }
    match name.as_str() {
        "status" => rest.is_empty().then_some(Invocation::Status),
        "lock" => rest.is_empty().then_some(Invocation::Lock),
        "list" => parse_list(rest),
        "match" => parse_match(rest),
        "generate" => parse_generate(rest),
        "read" => match rest {
            [reference] => Some(Invocation::Read {
                reference: Reference::parse(reference, scheme).ok()?,
            }),
            _ => None,
        },
        "totp" => match rest {
            [item] => Some(Invocation::Read {
                reference: Reference::parse(&format!("{scheme}://{item}/totp"), scheme).ok()?,
            }),
            _ => None,
        },
        "run" => parse_run(rest),
        "inject" => parse_inject(rest),
        "completions" => match rest {
            [shell] => Some(Invocation::Completions {
                shell: parse_shell(shell)?,
            }),
            _ => None,
        },
        _ => None,
    }
}

fn parse_list(rest: &[String]) -> Option<Invocation> {
    let mut query: Option<String> = None;
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--query=") {
            set_once(&mut query, value.to_string())?;
        } else if arg == "--query" {
            set_once(&mut query, iter.next()?.clone())?;
        } else {
            return None;
        }
    }
    Some(Invocation::List { query })
}

fn parse_match(rest: &[String]) -> Option<Invocation> {
    match rest {
        [target] if !target.starts_with('-') => Some(Invocation::Match {
            target: target.clone(),
        }),
        _ => None,
    }
}

fn parse_generate(rest: &[String]) -> Option<Invocation> {
    let mut length: Option<usize> = None;
    let mut no_symbols = false;
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--length=") {
            set_once(&mut length, value.parse().ok()?)?;
        } else if arg == "--length" {
            set_once(&mut length, iter.next()?.parse().ok()?)?;
        } else if arg == "--no-symbols" && !no_symbols {
            no_symbols = true;
        } else {
            return None;
        }
    }
    let mut options = PasswordOptions::default();
    if let Some(length) = length {
        options.length = length;
    }
    options.symbols = !no_symbols;
    Some(Invocation::Generate { options })
}

/// Everything after `--` is the program's own.
fn parse_run(rest: &[String]) -> Option<Invocation> {
    let split = rest.iter().position(|arg| arg == "--")?;
    let (flags, rest) = rest.split_at(split);
    let (program, args) = rest.get(1..)?.split_first()?;
    let profile = match flags {
        [] => None,
        [flag, path] if flag == "--env-file" => Some(PathBuf::from(path)),
        _ => return None,
    };
    Some(Invocation::Run {
        profile,
        program: program.clone(),
        args: args.to_vec(),
    })
}

fn parse_inject(rest: &[String]) -> Option<Invocation> {
    let mut template: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut overwrite = false;
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--in" => set_once(&mut template, PathBuf::from(iter.next()?))?,
            "--out" => set_once(&mut out, PathBuf::from(iter.next()?))?,
            "--force" if !overwrite => overwrite = true,
            _ => return None,
        }
    }
    // `--force` says something about a file, so it needs one.
    if overwrite && out.is_none() {
        return None;
    }
    Some(Invocation::Inject {
        template: template?,
        out,
        overwrite,
    })
}

fn parse_shell(name: &str) -> Option<Shell> {
    match name {
        "bash" => Some(Shell::Bash),
        "zsh" => Some(Shell::Zsh),
        "fish" => Some(Shell::Fish),
        "powershell" => Some(Shell::PowerShell),
        _ => None,
    }
}

/// Stores a flag's value, refusing a second occurrence.
fn set_once<T>(slot: &mut Option<T>, value: T) -> Option<()> {
    if slot.is_some() {
        return None;
    }
    *slot = Some(value);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[Command] = &[
        command("status"),
        command("lock"),
        command("list"),
        command("match"),
        command("generate"),
        command("read"),
        command("totp"),
        command("run"),
        command("inject"),
        command("completions"),
    ];

    const fn command(name: &'static str) -> Command {
        Command { name, summary: "" }
    }

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    fn read(line: &str) -> Option<Invocation> {
        parse(&words(line), "tv", ALL)
    }

    #[test]
    fn well_formed_lines_are_accepted() {
        for line in [
            "status",
            "lock",
            "list --query=git",
            "match https://example.test",
            "generate --length 24 --no-symbols",
            "read tv://item/password",
            "totp item",
            "run --env-file a.env -- prog --force",
            "inject --in a --out b --force",
            "completions zsh",
        ] {
            assert!(read(line).is_some(), "{line}");
        }
    }

    #[test]
    fn unknown_repeated_and_incomplete_lines_are_refused() {
        for line in [
            "",
            "unlock",
            "status now",
            "list --query a --query b",
            "match --all",
            "generate --length",
            "generate --length x",
            "generate --no-symbols --no-symbols",
            "read other://item/password",
            "run prog",
            "run --env-file -- prog",
            "run --",
            "inject --out b",
            "inject --in a --force",
            "inject --in a --in b",
            "completions tcsh",
        ] {
            assert!(read(line).is_none(), "{line}");
        }
    }

    #[test]
    fn a_run_names_its_profile_and_leaves_the_program_its_own_flags() {
        type Parts = (Option<PathBuf>, String, Vec<String>);
        fn run(line: &str) -> Option<Parts> {
            match read(line)? {
                Invocation::Run {
                    profile,
                    program,
                    args,
                } => Some((profile, program, args)),
                _ => None,
            }
        }
        assert_eq!(
            run("run --env-file a.env -- prog --env-file x -- y"),
            Some((
                Some(PathBuf::from("a.env")),
                "prog".to_string(),
                words("--env-file x -- y"),
            ))
        );
    }

    #[test]
    fn generate_takes_the_length_and_symbols_asked_for() {
        fn generate(line: &str) -> Option<(usize, bool)> {
            match read(line)? {
                Invocation::Generate { options } => Some((options.length, options.symbols)),
                _ => None,
            }
        }
        assert_eq!(
            generate("generate --length 24 --no-symbols"),
            Some((24, false))
        );
        assert_eq!(
            generate("generate"),
            Some((PasswordOptions::default().length, true))
        );
    }

    #[test]
    fn inject_keeps_its_template_output_and_overwrite() {
        fn inject(line: &str) -> Option<(PathBuf, Option<PathBuf>, bool)> {
            match read(line)? {
                Invocation::Inject {
                    template,
                    out,
                    overwrite,
                } => Some((template, out, overwrite)),
                _ => None,
            }
        }
        assert_eq!(
            inject("inject --in a --out b --force"),
            Some((PathBuf::from("a"), Some(PathBuf::from("b")), true))
        );
        assert_eq!(
            inject("inject --in a"),
            Some((PathBuf::from("a"), None, false))
        );
    }

    #[test]
    fn read_and_totp_name_the_field_asked_for() {
        fn reference(line: &str) -> Option<Reference> {
            match read(line)? {
                Invocation::Read { reference } => Some(reference),
                _ => None,
            }
        }
        let of = |collection: Option<&str>, field: &str| {
            Some(Reference {
                collection: collection.map(str::to_string),
                item: "item".to_string(),
                field: field.to_string(),
            })
        };
        assert_eq!(reference("read tv://item/password"), of(None, "password"));
        assert_eq!(reference("totp work/item"), of(Some("work"), "totp"));
    }

    #[test]
    fn a_command_the_program_does_not_offer_is_refused() {
        let offered = [command("status")];
        assert!(parse(&words("status"), "tv", &offered).is_some());
        assert!(parse(&words("lock"), "tv", &offered).is_none());
    }
}
