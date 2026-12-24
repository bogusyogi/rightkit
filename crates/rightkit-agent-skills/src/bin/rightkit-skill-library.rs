//! Check a skill library, write its manifest, or build its package.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rightkit_agent_skills::library::{
    self, package, LibraryError, LibraryNames, Release, VISIBILITIES,
};

const USAGE: &str = "usage: rightkit-skill-library manifest --config NAMES.json [--root DIR] \
[--out FILE] [--check] [--version V] [--source-commit SHA] [--visibility V]
       rightkit-skill-library package --config NAMES.json --out DIR [--root DIR] [--version V] \
[--source-commit SHA] [--visibility V]";

struct Options {
    package: bool,
    config: PathBuf,
    root: PathBuf,
    out: Option<PathBuf>,
    check: bool,
    release: Release,
}

fn options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut args = args;
    let package = match args.next().as_deref() {
        Some("manifest") => false,
        Some("package") => true,
        _ => return Err("the command is manifest or package".to_string()),
    };
    let (mut config, mut root, mut out, mut check) = (None, None, None, false);
    let mut release = Release::default();
    while let Some(arg) = args.next() {
        if arg == "--check" && !package {
            check = true;
            continue;
        }
        let (flag, value) = match arg.split_once('=') {
            Some((flag, value)) => (flag.to_string(), value.to_string()),
            None => {
                let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
                (arg, value)
            }
        };
        match flag.as_str() {
            "--config" => config = Some(PathBuf::from(value)),
            "--root" => root = Some(PathBuf::from(value)),
            "--out" => out = Some(PathBuf::from(value)),
            "--version" => release.version = Some(value),
            "--source-commit" => release.source_commit = Some(value),
            "--visibility" if VISIBILITIES.contains(&value.as_str()) => {
                release.visibility = Some(value);
            }
            "--visibility" => {
                return Err(format!(
                    "--visibility is one of {}",
                    VISIBILITIES.join(", ")
                ))
            }
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    let config = config.ok_or("--config is required")?;
    if package && out.is_none() {
        return Err("--out is required".to_string());
    }
    // The library is the folder that holds the names file, unless said otherwise.
    let root = root.unwrap_or_else(|| {
        config
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf()
    });
    Ok(Options {
        package,
        config,
        root,
        out,
        check,
        release,
    })
}

fn warn_rights(names: &LibraryNames, skills: &[String]) {
    if !skills.is_empty() {
        eprintln!(
            "rights not confirmed ({}-R16): {}",
            names.rule_prefix,
            skills.join(", ")
        );
    }
}

fn run(options: &Options, names: &LibraryNames) -> Result<ExitCode, LibraryError> {
    let root = std::path::absolute(&options.root)
        .map_err(|e| LibraryError::Invalid(format!("--root: {e}")))?;
    if options.package {
        let built = package::build(&root, names, &options.release)?;
        let out = options.out.clone().unwrap_or_default();
        let record = package::write(&built, &out)?;
        warn_rights(names, &built.unconfirmed_rights);
        println!("{}", record.render()?);
        return Ok(ExitCode::SUCCESS);
    }
    let out = options
        .out
        .clone()
        .unwrap_or_else(|| root.join("library").join("manifest.json"));
    let shown = out.to_string_lossy().replace('\\', "/");
    let built = library::build_manifest(&root, names, &options.release)?;
    let data = built.manifest.render()?;
    let count = built.manifest.skills.len();
    warn_rights(names, &built.unconfirmed_rights);
    if options.check {
        if std::fs::read(&out).ok().as_deref() != Some(data.as_slice()) {
            eprintln!("library manifest is out of date: {shown}");
            return Ok(ExitCode::FAILURE);
        }
        println!("library manifest ok ({count} skills)");
    } else {
        library::write_file(&out, &data)?;
        println!("wrote {shown} ({count} skills)");
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{USAGE}\nrightkit-skill-library: error: {error}");
            return ExitCode::from(2);
        }
    };
    match LibraryNames::load(&options.config).and_then(|names| run(&options, &names)) {
        Ok(code) => code,
        Err(LibraryError::Rules(errors)) => {
            for line in &errors {
                eprintln!("{line}");
            }
            if !options.package {
                eprintln!("{} library error(s)", errors.len());
            }
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
