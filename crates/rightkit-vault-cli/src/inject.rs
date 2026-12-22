//! Fills a template with owner-approved values, for an inject. The template is read once and its references are
//! planned. An existing output file is refused before the owner is asked. A template without references asks nothing
//! and never connects to the engine. The filled text is returned for printing, or written owner-only to a file.

use crate::owner::{ask, Action, Engine, OwnerError, Request};
use crate::template::{plan, render, TemplateError};
use crate::{read_text, write_private};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use zeroize::Zeroizing;

/// Where the filled text goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output<'a> {
    /// Returned to the caller, which prints it.
    Stdout,
    /// Written owner-only to `path`. Without `overwrite` an existing file is refused.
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
    if let Output::File { path, overwrite } = out {
        if !overwrite && path.exists() {
            return Err(InjectError::FileExists);
        }
    }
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
        ask(&*engine, request, cancel, wait).map_err(InjectError::Owner)?
    };
    let filled = render(&text, scheme, &refs, &values).map_err(InjectError::Template)?;
    match out {
        Output::Stdout => Ok(Some(filled)),
        Output::File { path, overwrite } => write_private(path, filled.as_bytes(), overwrite)
            .map(|()| None)
            .map_err(|_| InjectError::NotWritten),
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
            reply(json!({"request": "inj-1", "expires_in": 30})),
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

    #[test]
    fn a_denied_or_unreachable_owner_writes_no_file() -> TestResult {
        let template = scratch_path("denied-template");
        let out = scratch_path("denied-out");
        std::fs::remove_file(&out).ok();
        std::fs::write(&template, "token={{ example://i/one }}")?;
        let script = Script::new(vec![
            reply(json!({"request": "inj-2", "expires_in": 30})),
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
