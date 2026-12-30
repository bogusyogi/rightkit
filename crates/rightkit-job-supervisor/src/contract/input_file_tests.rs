use super::expand_input_file;

#[test]
fn option_values_are_not_expanded() {
    for option in ["--input", "--request-id", "--wait-timeout"] {
        let args = vec![option.into(), "--input-file".into()];
        assert_eq!(expand_input_file(args.clone()).unwrap(), args);
    }
}

#[test]
fn file_stdin_sentinel_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input");
    std::fs::write(&path, "-").unwrap();
    let args = vec!["--input-file".into(), path.to_string_lossy().into_owned()];
    assert_eq!(expand_input_file(args).unwrap_err().0, "bad_input");
}
