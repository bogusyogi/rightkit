//! The file-open command's client checks and service path check, against real files and folders.

use std::path::{Path, PathBuf};

use rightkit_agent_tools::file_open::{
    app_beside, bundle_beside, checked_open_path, executable_beside, existing_file, refusal,
    OpenError, Wording,
};
use rightkit_daemon::{ServiceError, ERROR_UNAVAILABLE};

const REFUSALS: &[&str] = &["locked", "not_found", "unsupported"];

fn wording() -> Wording<'static> {
    Wording::default()
}

#[test]
fn existing_file_returns_the_canonical_path_of_a_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("notes.md");
    std::fs::write(&file, "# notes").expect("write");
    let got = existing_file(Some(file.to_str().expect("utf-8")), &wording()).expect("file");
    let expected = std::fs::canonicalize(&file).expect("canonical");
    assert_eq!(PathBuf::from(got), expected);
}

#[test]
fn existing_file_refuses_a_missing_name() {
    for given in [None, Some(""), Some("   ")] {
        let error = existing_file(given, &wording()).expect_err("no name");
        assert_eq!(error.code, "bad_input");
        assert_eq!(error.message, wording().name_one_file);
    }
}

#[test]
fn existing_file_refuses_a_path_that_does_not_exist() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("absent.md");
    let error =
        existing_file(Some(missing.to_str().expect("utf-8")), &wording()).expect_err("missing");
    assert_eq!(error.code, "not_found");
    assert_eq!(error.message, wording().file_missing);
}

#[test]
fn existing_file_refuses_a_folder() {
    let dir = tempfile::tempdir().expect("temp dir");
    let error =
        existing_file(Some(dir.path().to_str().expect("utf-8")), &wording()).expect_err("folder");
    assert_eq!(error.code, "not_a_file");
    assert_eq!(error.message, wording().not_a_file);
}

#[test]
fn existing_file_uses_the_callers_wording() {
    let custom = Wording {
        name_one_file: "give a path",
        ..Wording::default()
    };
    let error = existing_file(None, &custom).expect_err("no name");
    assert_eq!(error, OpenError::new("bad_input", "give a path"));
}

#[test]
fn checked_path_accepts_an_absolute_openable_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("paper.pdf");
    std::fs::write(&file, b"%PDF").expect("write");
    let given = file.to_string_lossy().into_owned();
    let got = checked_open_path(&given, |_| true, &wording()).expect("accepted");
    assert_eq!(got, file);
}

#[test]
fn checked_path_refuses_a_relative_path() {
    let error = checked_open_path("relative/notes.md", |_| true, &wording()).expect_err("relative");
    assert_eq!(error.code, "not_found");
    assert_eq!(error.message, wording().file_missing);
}

#[test]
fn checked_path_refuses_a_missing_file_and_a_folder() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("absent.md");
    let error = checked_open_path(missing.to_str().expect("utf-8"), |_| true, &wording())
        .expect_err("missing");
    assert_eq!(error.code, "not_found");
    let folder = dir.path().to_string_lossy().into_owned();
    let error = checked_open_path(&folder, |_| true, &wording()).expect_err("folder");
    assert_eq!(error.code, "not_found");
}

#[test]
fn checked_path_refuses_a_format_the_app_does_not_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("archive.zip");
    std::fs::write(&file, b"PK").expect("write");
    let given = file.to_string_lossy().into_owned();
    let error = checked_open_path(&given, |path| path.ends_with(".md"), &wording())
        .expect_err("unsupported");
    assert_eq!(error.code, "unsupported");
    assert_eq!(error.message, wording().unsupported);
}

#[test]
fn checked_path_passes_the_path_text_to_the_format_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("sheet.csv");
    std::fs::write(&file, "a,b").expect("write");
    let given = file.to_string_lossy().into_owned();
    let expected = given.clone();
    let got = checked_open_path(
        &given,
        |path| {
            assert_eq!(path, expected);
            true
        },
        &wording(),
    );
    assert!(got.is_ok());
}

#[test]
fn refusal_keeps_the_app_codes_it_is_given() {
    for code in REFUSALS {
        let error = refusal(ServiceError::new(*code, "app said so"), REFUSALS);
        assert_eq!(error.code, *code);
        assert_eq!(error.message, "app said so");
    }
}

#[test]
fn refusal_maps_a_down_service_to_unreachable() {
    let error = refusal(ServiceError::new(ERROR_UNAVAILABLE, "no service"), REFUSALS);
    assert_eq!(error.code, "unreachable");
    assert_eq!(error.message, "no service");
}

#[test]
fn refusal_maps_any_other_failure_to_unknown() {
    let error = refusal(ServiceError::new("internal", "boom"), REFUSALS);
    assert_eq!(error.code, "unknown");
    assert_eq!(error.message, "boom");
}

#[test]
fn refusal_does_not_pass_a_code_the_app_did_not_name() {
    let error = refusal(ServiceError::new("not_found", "x"), &["locked"]);
    assert_eq!(error.code, "unknown");
}

#[test]
fn bundle_beside_finds_the_enclosing_app_bundle() {
    let program = Path::new("/Applications/Sample.app/Contents/MacOS/sample-cli");
    assert_eq!(
        bundle_beside(program),
        Some(PathBuf::from("/Applications/Sample.app"))
    );
}

#[test]
fn bundle_beside_is_none_outside_a_bundle() {
    assert_eq!(
        bundle_beside(Path::new("/usr/local/bin/sample-cli")),
        None
    );
}

#[test]
fn executable_beside_finds_a_file_next_to_the_program() {
    let dir = tempfile::tempdir().expect("temp dir");
    let program = dir.path().join("sample-cli");
    let app = dir.path().join("sample");
    std::fs::write(&app, b"bin").expect("write");
    assert_eq!(executable_beside(&program, "sample"), Some(app));
}

#[test]
fn executable_beside_is_none_when_the_file_is_missing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let program = dir.path().join("sample-cli");
    assert_eq!(executable_beside(&program, "sample"), None);
}

#[test]
fn app_beside_uses_the_executable_off_macos() {
    if cfg!(target_os = "macos") {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let program = dir.path().join("sample-cli");
    let app = dir.path().join("sample.exe");
    std::fs::write(&app, b"bin").expect("write");
    assert_eq!(app_beside(&program, "sample.exe"), Some(app));
}
