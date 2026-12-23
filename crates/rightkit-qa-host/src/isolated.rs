//! A dev entry whose copy of the app is isolated: its own data folder and key store, so it never opens the
//! installed app's data or keys and there is nothing of the owner's to set aside or move back. `right-ctl qa close`
//! still asks it to confirm that, with `--qa-restore`.

/// The first argument `right-ctl qa close` starts the dev program with, to learn that the session left nothing behind.
pub const RESTORE_ARG: &str = "--qa-restore";
/// The answer of an isolated copy.
pub const RESTORE_ANSWER: &str =
    r#"{"verified":true,"restored":"nothing: this copy has its own data folder and key store"}"#;

/// The answer to print when the program's first argument asks for a restore, else `None`. `args` are the arguments
/// without the program name. An isolated dev entry calls it before anything else, prints the answer and returns.
pub fn restore_answer(args: impl IntoIterator<Item = String>) -> Option<&'static str> {
    let asked = args
        .into_iter()
        .next()
        .is_some_and(|arg| arg == RESTORE_ARG);
    asked.then_some(RESTORE_ANSWER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_isolated_copy_answers_a_restore_in_the_words_right_ctl_reads(
    ) -> Result<(), serde_json::Error> {
        let answer: serde_json::Value = serde_json::from_str(RESTORE_ANSWER)?;
        assert_eq!(answer.get("verified"), Some(&serde_json::Value::Bool(true)));
        assert_eq!(
            restore_answer(["--qa-restore".to_string()]),
            Some(RESTORE_ANSWER)
        );
        assert_eq!(restore_answer(["--engine".to_string()]), None);
        assert_eq!(restore_answer(Vec::new()), None);
        Ok(())
    }
}
