//! `library/fixtures.json` holds two libraries and what the rules, the manifest and the package
//! must give for them: every error line, the manifest and record bytes, and the archive's tar.

use std::io::Read;

use serde_json::Value as Json;
use tempfile::TempDir;

use super::package::{self, ReleaseRecord};
use super::*;

fn fixtures() -> Json {
    serde_json::from_str(include_str!("library/fixtures.json")).unwrap()
}

fn names() -> LibraryNames {
    serde_json::from_value(fixtures()["names"].clone()).unwrap()
}

fn put(root: &Path, rel: &str, text: &str) {
    let path = rel
        .split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn library_of(which: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in fixtures()[which].as_object().unwrap() {
        put(dir.path(), rel, text.as_str().unwrap());
    }
    dir
}

fn errors_of(root: &Path) -> Vec<String> {
    match build_manifest(root, &names(), &Release::default()) {
        Err(LibraryError::Rules(errors)) => errors,
        other => panic!("expected rule errors, got {other:?}"),
    }
}

fn release() -> Release {
    Release {
        source_commit: Some("abc123é".to_string()),
        ..Release::default()
    }
}

#[test]
fn a_broken_library_reports_every_broken_rule() {
    let dir = library_of("broken");
    let expected: Vec<String> =
        serde_json::from_value(fixtures()["broken_errors"].clone()).unwrap();
    assert_eq!(errors_of(dir.path()), expected);
}

#[test]
fn a_missing_library_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(errors_of(dir.path()), ["T01-R10 library/ does not exist"]);
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_is_an_error() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "shut/kept.md", "kept");
    let shut = dir.path().join("shut");
    let allow = |mode| {
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o000);
    // Root reads it all the same, so there is nothing to report then.
    let shut_out = std::fs::read_dir(&shut).is_err();
    let mut errors = Vec::new();
    let listed = list_files(dir.path(), "T01-R10", "core/x", &mut errors);
    allow(0o700);
    listed.unwrap();
    assert_eq!(errors.len(), usize::from(shut_out), "{errors:?}");
}

#[test]
fn the_limits_themselves_are_allowed() {
    let dir = tempfile::tempdir().unwrap();
    for (name, tier, length) in [("short", "domain", 140), ("steady", "always", 200)] {
        let text = format!(
            "---\nname: {name}\ndescription: {}\nmetadata:\n  kit:\n    domain: core\n    tier: {tier}\n    version: 1.0.0\n    effects: []\n    host_requirements: []\n    phone_capable: true\n---\n{}",
            "é".repeat(length),
            "b".repeat(SKILL_BODY_LIMIT)
        );
        put(dir.path(), &format!("library/core/{name}/SKILL.md"), &text);
    }
    let built = build_manifest(dir.path(), &names(), &Release::default()).unwrap();
    assert_eq!(built.manifest.skills.len(), 2);
    assert_eq!(built.manifest.package.version, "1.0.1");
    assert_eq!(built.manifest.package.visibility, "unconfirmed");
    assert_eq!(built.manifest.package.source_commit, None);
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_refused() {
    use std::os::unix::fs::symlink;
    let dir = library_of("good");
    let root = dir.path();
    let target = root.join("library/core/alpha");
    symlink(&target, root.join("library/core/linked")).unwrap();
    symlink(&target, root.join("library/core/alpha/again")).unwrap();
    symlink(&target, root.join("library/top")).unwrap();
    symlink(&target, root.join("skills/linked")).unwrap();
    assert_eq!(
        errors_of(root),
        [
            "T01-R15 library/core/alpha: symbolic link again",
            "T01-R15 library/core/linked is a symbolic link",
            "T01-R15 library/top is a symbolic link",
            "T01-R15 skills/linked is a symbolic link",
        ]
    );
}

#[test]
fn the_manifest_bytes_match() {
    let dir = library_of("good");
    let built = build_manifest(dir.path(), &names(), &release()).unwrap();
    let text = String::from_utf8(built.manifest.render().unwrap()).unwrap();
    assert_eq!(text, fixtures()["manifest"].as_str().unwrap());
    assert_eq!(built.unconfirmed_rights, ["alpha"]);
}

#[test]
fn stated_release_values_win() {
    let dir = library_of("good");
    let stated = Release {
        version: Some("9.9.9".to_string()),
        visibility: Some("private".to_string()),
        source_commit: None,
    };
    let package = build_manifest(dir.path(), &names(), &stated)
        .unwrap()
        .manifest
        .package;
    assert_eq!(
        (package.version.as_str(), package.visibility.as_str()),
        ("9.9.9", "private")
    );
}

#[test]
fn the_package_bytes_and_record_match() {
    let fixtures = fixtures();
    let dir = library_of("good");
    let out = tempfile::tempdir().unwrap();
    let built = package::build(dir.path(), &names(), &release()).unwrap();
    let paths: Vec<&str> = built.members.iter().map(|m| m.path.as_str()).collect();
    let expected: Vec<String> = serde_json::from_value(fixtures["members"].clone()).unwrap();
    assert_eq!(paths, expected);

    let record = package::write(&built, out.path()).unwrap();
    let archive = std::fs::read(out.path().join("skill-library-2.3.4.tar.gz")).unwrap();
    assert_eq!(archive, package::tarball(&built.members).unwrap());
    let head: String = archive[..10].iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(head, fixtures["archive_head"].as_str().unwrap());
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(archive.as_slice())
        .read_to_end(&mut tar)
        .unwrap();
    assert_eq!(sha256_bytes(&tar), fixtures["tar_sha256"].as_str().unwrap());
    assert_eq!(record.archive_sha256, sha256_bytes(&archive));
    assert_eq!(record.archive_size, archive.len());

    let written = std::fs::read_to_string(out.path().join("skill-library-2.3.4.json")).unwrap();
    assert_eq!(written, format!("{}\n", record.render().unwrap()));
    // Apple's zlib may compress the same tar to other bytes.
    #[cfg(not(target_os = "macos"))]
    assert_eq!(written, fixtures["record"].as_str().unwrap());

    let tree = out.path().join("skill-library").join("2.3.4");
    for member in &built.members {
        let path = member
            .path
            .split('/')
            .fold(tree.clone(), |p, part| p.join(part));
        assert_eq!(std::fs::read(path).unwrap(), member.data, "{}", member.path);
    }
}

#[test]
fn the_record_is_ascii() {
    let record = ReleaseRecord {
        schema: 1,
        kind: package::KIND.to_string(),
        name: "é\u{7f}".to_string(),
        version: "1.0.0".to_string(),
        visibility: "public".to_string(),
        manifest_sha256: String::new(),
        skills: 0,
        files: 0,
        archive: String::new(),
        archive_sha256: String::new(),
        archive_size: 0,
    };
    assert!(record
        .render()
        .unwrap()
        .contains("\"name\": \"\\u00e9\\u007f\""));
}

#[test]
fn every_name_list_is_required() {
    let mut value = fixtures()["names"].clone();
    value.as_object_mut().unwrap().remove("tools");
    assert!(serde_json::from_value::<LibraryNames>(value).is_err());
}
