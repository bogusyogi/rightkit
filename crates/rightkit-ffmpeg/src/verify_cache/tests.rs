#![cfg(unix)]

use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use crate::{
    digest_computations, resolve_ffmpeg, sha256_file, verify_cache_clear, verify_ffmpeg, Artifact,
    ArtifactStatus, Attribution, MediaError, ResolutionRequest, Tool, VerifiedFfmpeg,
    DECODE_VARIANT,
};

const T: Duration = Duration::from_secs(20);

/// The cache is process-wide, so these tests run one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A stand-in `ffmpeg` that passes the build probe and records each run in `marker`.
fn fake_ffmpeg(dir: &Path, marker: &Path) -> PathBuf {
    let path = dir.join("fake-ffmpeg");
    write_script(&path, marker, "fixture-one");
    path
}

fn write_script(path: &Path, marker: &Path, tag: &str) {
    let body = format!(
            "#!/bin/sh\necho probe >> '{}'\nprintf 'ffmpeg version 7.1.5 {tag}\\nconfiguration: --disable-gpl --disable-nonfree --disable-autodetect\\n'\n",
            marker.display()
        );
    let mut file = fs::File::create(path).unwrap();
    file.write_all(body.as_bytes()).unwrap();
    file.sync_all().unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn artifact_for(digest: &str) -> Artifact {
    Artifact {
        id: "ffmpeg-cache-fixture".into(),
        tool: Tool::Ffmpeg,
        variant: DECODE_VARIANT.into(),
        os: "macos".into(),
        arch: "aarch64".into(),
        version: "7.1.5".into(),
        status: ArtifactStatus::Approved,
        sha256: Some(digest.into()),
        content_sha256: Some(digest.into()),
        size: None,
        source_sha256: "de668509caf9e35e3cd162473441fdb29538c6d96ed080292b3cf9e6fc5d558f".into(),
        attribution: Attribution {
            license_spdx: "LGPL-2.1-or-later".into(),
            source_url: "https://ffmpeg.org/releases/ffmpeg-7.1.5.tar.xz".into(),
            build_provenance: "BUILD-NOTES.txt".into(),
            notice_files: vec!["COPYING.LGPLv2.1".into(), "BUILD-NOTES.txt".into()],
            components: vec![],
        },
        required_configure_flags: vec![
            "--disable-gpl".into(),
            "--disable-nonfree".into(),
            "--disable-autodetect".into(),
        ],
        pending: None,
        archive: None,
    }
}

fn resolve_and_verify(artifact: &Artifact, path: &Path) -> Result<VerifiedFfmpeg, MediaError> {
    let resolved = resolve_ffmpeg(
        artifact,
        &ResolutionRequest {
            override_path: Some(path.to_owned()),
            bundled_paths: vec![],
            development_path: None,
            allow_development_path: false,
        },
    )?;
    verify_ffmpeg(resolved, T)
}

fn marker_runs(marker: &Path) -> usize {
    fs::read_to_string(marker).map_or(0, |text| text.lines().count())
}

#[test]
fn a_second_verification_of_the_same_binary_hashes_and_probes_nothing() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("probe-runs");
    let bin = fake_ffmpeg(dir.path(), &marker);
    let artifact = artifact_for(&sha256_file(&bin).unwrap());
    verify_cache_clear();

    let before = digest_computations();
    let first = resolve_and_verify(&artifact, &bin).unwrap();
    assert_eq!(digest_computations() - before, 1);
    assert_eq!(marker_runs(&marker), 1);

    let before = digest_computations();
    let second = resolve_and_verify(&artifact, &bin).unwrap();
    assert_eq!(digest_computations() - before, 0, "cache hit must not hash");
    assert_eq!(marker_runs(&marker), 1, "cache hit must not run -version");
    assert_eq!(first.path(), second.path());
}

#[test]
fn a_touched_file_is_verified_again_and_a_rewritten_file_is_rejected() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("probe-runs");
    let bin = fake_ffmpeg(dir.path(), &marker);
    let artifact = artifact_for(&sha256_file(&bin).unwrap());
    verify_cache_clear();
    resolve_and_verify(&artifact, &bin).unwrap();

    // Same bytes, new mtime: the key changes, so the digest and probe run again.
    let later = SystemTime::now() + Duration::from_secs(86_400);
    fs::File::options()
        .write(true)
        .open(&bin)
        .unwrap()
        .set_modified(later)
        .unwrap();
    let before = digest_computations();
    resolve_and_verify(&artifact, &bin).unwrap();
    assert_eq!(digest_computations() - before, 1, "touch must re-hash");
    assert_eq!(marker_runs(&marker), 2, "touch must re-probe");

    // Different bytes under the same path: the digest no longer matches.
    let _ = fs::remove_file(&bin);
    write_script(&bin, &marker, "tampered-build");
    assert!(matches!(
        resolve_and_verify(&artifact, &bin),
        Err(MediaError::DigestMismatch { .. })
    ));
}

#[test]
fn clearing_the_cache_forces_a_fresh_verification() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("probe-runs");
    let bin = fake_ffmpeg(dir.path(), &marker);
    let artifact = artifact_for(&sha256_file(&bin).unwrap());
    verify_cache_clear();
    resolve_and_verify(&artifact, &bin).unwrap();

    verify_cache_clear();
    let before = digest_computations();
    resolve_and_verify(&artifact, &bin).unwrap();
    assert_eq!(digest_computations() - before, 1);
    assert_eq!(marker_runs(&marker), 2);
}
