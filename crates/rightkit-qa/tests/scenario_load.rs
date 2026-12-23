use rightkit_qa::scenario::Scenario;

#[test]
fn a_step_with_always_or_when_is_refused_by_file_and_step() {
    let load = |file: &str, extra: &str| {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(file);
        let text = format!(
            "name = \"X-1\"\n[[step]]\nkind = \"cli\"\n[[step]]\nkind = \"cli\"\nlabel = \"put it back\"\n{extra}\n"
        );
        std::fs::write(&path, text).expect("scenario file");
        Scenario::load(&path)
            .map(|scenario| scenario.steps.len())
            .map_err(|error| error.0)
    };

    assert_eq!(load("plain.scenario.toml", ""), Ok(2));
    for (word, line) in [("always", "always = true"), ("when", "when = \"macos\"")] {
        let file = format!("{word}.scenario.toml");
        let refused = load(&file, line).expect_err(word);
        for part in [file.as_str(), "step 2 (put it back)", &format!("`{word}`")] {
            assert!(refused.contains(part), "{part}: {refused}");
        }
    }
}
