//! Fills a template with owner-approved values, for an inject. The template is read once and its references are
//! planned. An existing output file is refused before the owner is asked. A template without references asks nothing
//! and never connects to the engine. The filled text is returned for printing, or written owner-only to a file.
//! The approval names that file by its absolute path, and that path is the one written.

use crate::owner::{ask, ask_to_write, Action, Engine, OwnerError, Request};
use crate::template::{plan, render, TemplateError};
use crate::{read_text, write_private};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use zeroize::Zeroizing;

/// Where the filled text goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output<'a> {
    /// Returned to the caller, which prints it.
    Stdout,
    /// Written owner-only to `path`. Without `overwrite` an existing file is refused. A symbolic link, a directory
    /// or anything else that is not a regular file is refused either way.
    File { path: &'a Path, overwrite: bool },
}

/// Why an inject did not finish. `Connect` carries the error of the caller's `connect`, so the caller keeps its own
/// refusal.
#[derive(Debug)]
pub enum InjectError<E> {
    /// The template could not be read, or is over the size limit.
    Unreadable,
    /// The template holds a bad reference, or the text could not be rendered.
    Template(TemplateError),
    /// The output file exists and `overwrite` is off. Checked before the owner is asked.
    FileExists,
    /// The filled text could not be written.
    NotWritten,
    /// `connect` could not reach the engine.
    Connect(E),
    /// The owner request ended without values.
    Owner(OwnerError),
}

/// Fills `template` for `scheme`. `connect` runs only when the template has a reference, before the owner is asked.
/// Returns `Some(text)` for [`Output::Stdout`], and `None` once the text is written to a file.
pub fn inject<'e, E>(
    template: &Path,
    scheme: &str,
    out: Output<'_>,
    connect: impl FnOnce() -> Result<Box<dyn Engine + 'e>, E>,
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<Option<Zeroizing<String>>, InjectError<E>> {
    let text = read_text(template).map_err(|_| InjectError::Unreadable)?;
    let refs = plan(&text, scheme).map_err(InjectError::Template)?;
    let file = match out {
        Output::Stdout => None,
        Output::File { path, overwrite } => Some((path, target(path, overwrite)?, overwrite)),
    };
    let values = if refs.is_empty() {
        Vec::new()
    } else {
        let engine = connect().map_err(InjectError::Connect)?;
        let request = Request {
            action: Action::Inject,
            refs: refs.clone(),
            program: None,
            args: Vec::new(),
        };
        match &file {
            None => ask(&*engine, request, cancel, wait),
            Some((_, approved, overwrite)) => {
                let shown = approved.to_str().ok_or(InjectError::NotWritten)?;
                ask_to_write(&*engine, request, shown, *overwrite, cancel, wait)
            }
        }
        .map_err(InjectError::Owner)?
    };
    let filled = render(&text, scheme, &refs, &values).map_err(InjectError::Template)?;
    let Some((path, approved, overwrite)) = file else {
        return Ok(Some(filled));
    };
    // A directory of the path, or the file itself, may have been swapped for a link while the owner decided.
    if target::<E>(path, overwrite).ok().as_ref() != Some(&approved) {
        return Err(InjectError::NotWritten);
    }
    write_private(&approved, filled.as_bytes(), overwrite)
        .map(|()| None)
        .map_err(|_| InjectError::NotWritten)
}

/// The file `path` really writes: absolute, the links in its directories resolved, its last name kept. What is there
/// already must be a regular file, and only with `overwrite`.
fn target<E>(path: &Path, overwrite: bool) -> Result<PathBuf, InjectError<E>> {
    let name = path.file_name().ok_or(InjectError::NotWritten)?;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let target = std::fs::canonicalize(directory)
        .map_err(|_| InjectError::NotWritten)?
        .join(name);
    match std::fs::symlink_metadata(&target) {
        Ok(_) if !overwrite => Err(InjectError::FileExists),
        Ok(found) if found.is_file() => Ok(target),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(target),
        _ => Err(InjectError::NotWritten),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::testing::{reply, Script};
    use crate::owner::EngineError;
    use serde_json::{json, Value};
    use std::cell::Cell;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const SCHEME: &str = "example";

    /// Lends the script to `inject`, so a test can read what was sent afterwards.
    impl Engine for &Script {
        fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
            <Script as Engine>::call(self, method, params)
        }
    }

    fn scratch_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "rightkit-vault-cli-inject-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn a_template_without_references_prints_without_connecting() -> TestResult {
        let template = scratch_path("plain-template");
        std::fs::write(&template, "no secret here {{ not a reference }}")?;
        let connected = Cell::new(false);
        let filled = inject(
            &template,
            SCHEME,
            Output::Stdout,
            || {
                connected.set(true);
                Ok::<Box<dyn Engine>, ()>(Box::new(Script::new(Vec::new())))
            },
            &AtomicBool::new(false),
            &|_: Duration| {},
        );
        std::fs::remove_file(&template)?;
        let text = filled
            .map_err(|_| "inject failed")?
            .ok_or("nothing printed")?;
        assert_eq!(text.as_str(), "no secret here {{ not a reference }}");
        assert!(!connected.get());
        Ok(())
    }

    #[test]
    fn an_existing_output_is_refused_before_the_owner_is_asked() -> TestResult {
        let template = scratch_path("refused-template");
        let out = scratch_path("refused-out");
        std::fs::write(&template, "{{ example://i/one }}")?;
        std::fs::write(&out, "already here")?;
        let connected = Cell::new(false);
        let result = inject(
            &template,
            SCHEME,
            Output::File {
                path: &out,
                overwrite: false,
            },
            || {
                connected.set(true);
                Ok::<Box<dyn Engine>, ()>(Box::new(Script::new(Vec::new())))
            },
            &AtomicBool::new(false),
            &|_: Duration| {},
        );
        let kept = std::fs::read(&out)?;
        std::fs::remove_file(&template)?;
        std::fs::remove_file(&out)?;
        assert!(matches!(result, Err(InjectError::FileExists)));
        assert!(!connected.get());
        assert_eq!(kept, b"already here");
        Ok(())
    }

    #[test]
    fn approved_values_are_written_to_a_private_file() -> TestResult {
        let template = scratch_path("filled-template");
        let out = scratch_path("filled-out");
        std::fs::remove_file(&out).ok();
        std::fs::write(&template, "token={{ example://i/one }}")?;
        let script = Script::new(vec![
            reply(json!({"request": "inj-1", "expires_in": 30, "names_target": true})),
            reply(json!({"state": "approved", "values": ["synthetic-token"]})),
        ]);
        let result = inject(
            &template,
            SCHEME,
            Output::File {
                path: &out,
                overwrite: false,
            },
            || Ok::<Box<dyn Engine + '_>, ()>(Box::new(&script)),
            &AtomicBool::new(false),
            &|_: Duration| {},
        );
        let written = std::fs::read(&out);
        std::fs::remove_file(&template)?;
        std::fs::remove_file(&out)?;
        assert!(matches!(result, Ok(None)));
        assert_eq!(written?, b"token=synthetic-token");
        let sent = script.params(0).ok_or("no request sent")?;
        assert_eq!(sent.get("action"), Some(&json!("inject")));
        Ok(())
    }

    /// Audit 021-1: the approval named no file, and `--force` wrote through a link to any file.
    #[cfg(unix)]
    #[test]
    fn the_approval_names_the_file_and_a_link_is_not_followed() -> TestResult {
        let template = scratch_path("named-template");
        let out = scratch_path("named-out");
        let link = scratch_path("named-link");
        std::fs::remove_file(&link).ok();
        std::fs::write(&template, "token={{ example://i/one }}")?;
        std::fs::write(&out, "already here")?;
        std::os::unix::fs::symlink(&out, &link)?;
        let script = Script::new(vec![
            reply(json!({"request": "inj-3", "expires_in": 30, "names_target": true})),
            reply(json!({"state": "approved", "values": ["synthetic-token"]})),
        ]);
        let run = |path: &Path| {
            inject(
                &template,
                SCHEME,
                Output::File {
                    path,
                    overwrite: true,
                },
                || Ok::<Box<dyn Engine + '_>, ()>(Box::new(&script)),
                &AtomicBool::new(false),
                &|_: Duration| {},
            )
        };
        let through_link = run(&link);
        let asked_for_link = script.params(0).is_some();
        let kept = std::fs::read(&out)?;
        let replaced = run(&out);
        let written = std::fs::read(&out)?;
        let absolute = std::fs::canonicalize(&out)?;
        std::fs::remove_file(&template)?;
        std::fs::remove_file(&link)?;
        std::fs::remove_file(&out)?;
        assert!(matches!(through_link, Err(InjectError::NotWritten)));
        assert!(!asked_for_link);
        assert_eq!(kept, b"already here");
        assert!(matches!(replaced, Ok(None)));
        assert_eq!(written, b"token=synthetic-token");
        let sent = script.params(0).ok_or("no request sent")?;
        assert_eq!(sent.get("target"), Some(&json!(absolute.to_str())));
        assert_eq!(sent.get("overwrite"), Some(&json!(true)));
        Ok(())
    }

    #[test]
    fn a_denied_or_unreachable_owner_writes_no_file() -> TestResult {
        let template = scratch_path("denied-template");
        let out = scratch_path("denied-out");
        std::fs::remove_file(&out).ok();
        std::fs::write(&template, "token={{ example://i/one }}")?;
        let script = Script::new(vec![
            reply(json!({"request": "inj-2", "expires_in": 30, "names_target": true})),
            reply(json!({"state": "denied"})),
        ]);
        let output = Output::File {
            path: &out,
            overwrite: false,
        };
        let denied = inject(
            &template,
            SCHEME,
            output,
            || Ok::<Box<dyn Engine + '_>, ()>(Box::new(&script)),
            &AtomicBool::new(false),
            &|_: Duration| {},
        );
        let unreachable = inject(
            &template,
            SCHEME,
            output,
            || Err::<Box<dyn Engine>, ()>(()),
            &AtomicBool::new(false),
            &|_: Duration| {},
        );
        let written = out.exists();
        std::fs::remove_file(&template)?;
        assert!(matches!(
            denied,
            Err(InjectError::Owner(OwnerError::Denied))
        ));
        assert!(matches!(unreachable, Err(InjectError::Connect(()))));
        assert!(!written);
        Ok(())
    }
}
