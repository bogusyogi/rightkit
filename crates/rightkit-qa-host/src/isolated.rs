//! A dev entry whose copy of the app is isolated: its own data folder and key store, so it never opens the
//! installed app's data or keys and there is nothing of the owner's to set aside or move back. `right-ctl qa close`
//! asks which cleanup applies with `--qa-restore`. Only the external tester can compare owner roots.

use crate::OwnerSession;
use std::ffi::OsString;

/// The first argument `right-ctl qa close` starts the dev program with, to learn that the session left nothing behind.
pub const RESTORE_ARG: &str = "--qa-restore";
/// An isolated process has no snapshot. This reports its policy, never a verified restoration.
pub const RESTORE_ANSWER: &str = r#"{"mode":"isolated","restore_required":false,"pending":false}"#;

/// The answer to print when the program's first argument asks for a restore, else `None`. `args` are the arguments
/// without the program name. An isolated dev entry calls it before anything else, prints the answer and returns.
pub fn restore_answer(args: impl IntoIterator<Item = String>) -> Option<&'static str> {
    let asked = args
        .into_iter()
        .next()
        .is_some_and(|arg| arg == RESTORE_ARG);
    asked.then_some(RESTORE_ANSWER)
}

/// The data folder of one QA run of an isolated copy: `root` itself when `value` is unset, else `<root>/<name>`, so a
/// new name starts on a new folder and the same name opens the same folder again. `value` is what the app read from its
/// variable `var`. Only `run-` followed by lower-case letters, digits and inner hyphens, at most 64 bytes, is taken, so
/// no value can name a folder outside `root`. No folder is ever cleared or deleted. A run's folder name is leaked: the
/// identity that holds it lives as long as the process, so call this once.
pub fn run_folder(
    root: &'static str,
    var: &str,
    value: Option<OsString>,
) -> Result<&'static str, String> {
    let Some(value) = value else {
        return Ok(root);
    };
    let name = value
        .into_string()
        .map_err(|_| format!("{var} is not text"))?;
    let tail = name.strip_prefix("run-").unwrap_or_default();
    let plain = !tail.is_empty()
        && name.len() <= 64
        && !tail.ends_with('-')
        && tail
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !plain {
        return Err(format!("{var} is not the name of a tester run"));
    }
    Ok(Box::leak(format!("{root}/{name}").into_boxed_str()))
}

/// What the dev entry must have before it runs, or the end of the process with 3: running on without its tester
/// identity would open the owner's data. `program` is the name the message starts with.
pub fn or_exit<T>(program: &str, taken: Result<T, String>) -> T {
    taken.unwrap_or_else(|error| {
        eprintln!("{program}: {error}");
        std::process::exit(3)
    })
}

/// Admits this launch as the one `right-ctl qa open` started, or ends the process with 3. Hold the result until the app
/// ends: it is the tester's admission, for this launch only.
pub fn admit_or_exit(program: &str) -> OwnerSession {
    or_exit(
        program,
        rightkit_control::admit_dev_entry()
            .map_err(|error| format!("{error}; open it with `right-ctl qa open`")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_isolated_copy_answers_a_restore_in_the_words_right_ctl_reads(
    ) -> Result<(), serde_json::Error> {
        let answer: serde_json::Value = serde_json::from_str(RESTORE_ANSWER)?;
        assert_eq!(answer["mode"], "isolated");
        assert_eq!(answer["restore_required"], false);
        assert_eq!(answer["pending"], false);
        assert!(answer.get("verified").is_none());
        assert_eq!(
            restore_answer(["--qa-restore".to_string()]),
            Some(RESTORE_ANSWER)
        );
        assert_eq!(restore_answer(["--engine".to_string()]), None);
        assert_eq!(restore_answer(Vec::new()), None);
        Ok(())
    }

    #[test]
    fn a_run_names_one_folder_under_the_tester_root_and_nothing_else() {
        let folder = |name: &str| run_folder("app-dev", "APP_DEV_RUN", Some(name.into()));
        assert_eq!(folder("run-18f-42"), Ok("app-dev/run-18f-42"));
        assert_eq!(run_folder("app-dev", "APP_DEV_RUN", None), Ok("app-dev"));
        for refused in [
            "",
            "run-",
            "run-a-",
            "data",
            "..",
            "run-..",
            "run-a/../..",
            "run-a\\b",
            "/run-a",
            "run-A",
        ] {
            assert!(folder(refused).is_err(), "{refused}");
        }
    }
}
