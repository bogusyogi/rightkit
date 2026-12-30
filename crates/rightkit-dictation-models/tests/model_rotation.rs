use rightkit_dictation_models::model_fetch::{self, REQUIRED_FILES};
use rightkit_dictation_models::{model_paths, retired_model_cleanup};
use std::fs;
use std::path::Path;

fn write_coreml_bundle(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("pipeline.json"), b"{}").unwrap();
    fs::write(dir.join("vocab.txt"), b"a\n").unwrap();
    for stage in ["MelSpectrogram", "AudioEncoder", "TextDecoder", "Joint"] {
        fs::create_dir_all(dir.join(format!("{stage}.mlmodelc"))).unwrap();
    }
}

#[cfg(not(target_os = "macos"))]
fn write_windows_tdt(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    for name in [
        "config.json",
        "encoder-model.onnx",
        "decoder_joint-model.onnx",
        "mel_nemo.onnx",
        "mel_nemo.onnx.data",
        "vocab.txt",
    ] {
        fs::write(dir.join(name), b"test").unwrap();
    }
}

#[test]
fn sha256_matches_known_vector() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("abc.txt");
    fs::write(&file, b"abc").unwrap();
    assert_eq!(
        model_fetch::sha256_file(&file).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn manifest_parses_and_an_absent_manifest_is_none() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("parakeet_rnnt.manifest.json"),
        br#"{"base_url":"https://example.test/models","files":[{"name":"config.json","sha256":"deadbeef"}]}"#,
    )
    .unwrap();
    let manifest = model_fetch::load_manifest(dir.path(), "parakeet_rnnt")
        .unwrap()
        .unwrap();
    assert_eq!(manifest.base_url, "https://example.test/models");
    assert_eq!(manifest.files.len(), 1);
    assert_eq!(manifest.files[0].name, "config.json");
    assert!(model_fetch::load_manifest(dir.path(), "nope")
        .unwrap()
        .is_none());
}

#[test]
fn ensure_model_errors_when_absent_and_no_source() {
    let base = tempfile::tempdir().unwrap();
    let error =
        model_fetch::ensure_model(base.path(), "parakeet_rnnt", REQUIRED_FILES).unwrap_err();
    assert!(
        error.contains("no download source configured"),
        "expected actionable error, got: {error}"
    );
    assert!(
        !error.contains("MODEL_BASE_URL"),
        "release builds ignore that variable, so the error must not name it: {error}"
    );
}

#[test]
fn ensure_model_ok_when_files_present() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("parakeet_rnnt");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.json"), b"{}").unwrap();
    fs::write(dir.join("vocab.txt"), b"a\n").unwrap();
    fs::write(dir.join("encoder-model.int8.onnx"), b"x").unwrap();
    fs::write(dir.join("decoder_joint-model.int8.onnx"), b"x").unwrap();
    let resolved = model_fetch::ensure_model(base.path(), "parakeet_rnnt", REQUIRED_FILES).unwrap();
    assert_eq!(resolved, dir);
}

#[test]
fn reject_path_traversal_blocks_dotdot_and_absolute_but_allows_clean_name() {
    assert!(model_fetch::reject_path_traversal("../evil.onnx").is_err());
    assert!(model_fetch::reject_path_traversal("sub/../../evil.onnx").is_err());
    assert!(model_fetch::reject_path_traversal("/etc/passwd").is_err());
    #[cfg(windows)]
    assert!(model_fetch::reject_path_traversal(r"C:\Windows\system32\evil.dll").is_err());
    assert!(model_fetch::reject_path_traversal("config.json").is_ok());
    assert!(model_fetch::reject_path_traversal("encoder-model.int8.onnx").is_ok());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn windows_prefers_newest_retired_revision_and_the_current_wins_only_when_activated() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_OLDEST_SUBDIR));
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_OLDEST_SUBDIR
    );
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_OLDER_SUBDIR));
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_OLDER_SUBDIR
    );
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_V3_STATIC_SUBDIR));
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_V3_STATIC_SUBDIR
    );
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR));
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR
    );

    // The current model on disk without its own activated marker: the retired one serves.
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_CURRENT_SUBDIR));
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR
    );
    // The previous revision's activated marker never authorizes the current one.
    fs::write(
        root.join(model_paths::WINDOWS_TDT_PREVIOUS_ACTIVATED_MARKER),
        b"verified\n",
    )
    .unwrap();
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR
    );
    assert!(retired_model_cleanup::windows_tdt_replacement_pending_for_root(root));
    assert_eq!(
        retired_model_cleanup::reclaim_superseded_windows_tdt_for_root(root),
        None
    );
    assert!(root.join(model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR).is_dir());

    fs::write(
        root.join(model_paths::WINDOWS_TDT_ACTIVATED_MARKER),
        b"verified\n",
    )
    .unwrap();
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_CURRENT_SUBDIR
    );
    assert!(!retired_model_cleanup::windows_tdt_replacement_pending_for_root(root));
    assert!(retired_model_cleanup::reclaim_superseded_windows_tdt_for_root(root).is_some());
    for (subdir, _) in model_paths::RETIRED_TDT_MODELS {
        assert!(!root.join(subdir).exists(), "{subdir} must be reclaimed");
    }
    assert!(root.join(model_paths::WINDOWS_TDT_CURRENT_SUBDIR).is_dir());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn reclaim_never_removes_retired_fallbacks_while_activation_is_unfinished() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let previous = root.join(model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR);
    write_windows_tdt(&previous);
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_CURRENT_SUBDIR));
    fs::write(
        root.join(model_paths::WINDOWS_TDT_ACTIVATING_MARKER),
        b"loading\n",
    )
    .unwrap();
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_CURRENT_SUBDIR
    );
    assert!(retired_model_cleanup::windows_tdt_replacement_pending_for_root(root));
    assert_eq!(
        retired_model_cleanup::reclaim_superseded_windows_tdt_for_root(root),
        None
    );
    assert!(previous.is_dir());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn interrupted_activation_removes_unverified_current_and_preserves_previous() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let previous = root.join(model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR);
    let current = root.join(model_paths::WINDOWS_TDT_CURRENT_SUBDIR);
    write_windows_tdt(&previous);
    write_windows_tdt(&current);
    fs::write(
        root.join(model_paths::WINDOWS_TDT_ACTIVATING_MARKER),
        b"loading\n",
    )
    .unwrap();

    assert!(retired_model_cleanup::recover_interrupted_windows_tdt_activation_for_root(root));
    assert!(!current.exists());
    assert!(previous.is_dir());
    assert!(!root
        .join(model_paths::WINDOWS_TDT_ACTIVATING_MARKER)
        .exists());
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn windows_current_readiness_requires_the_complete_fileset() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(model_paths::WINDOWS_TDT_CURRENT_SUBDIR);
    write_windows_tdt(&dir);
    assert!(model_paths::local_asr_ready(
        &dir,
        model_paths::WINDOWS_TDT_CURRENT_SUBDIR
    ));
    fs::remove_file(dir.join("mel_nemo.onnx.data")).unwrap();
    assert!(!model_paths::local_asr_ready(
        &dir,
        model_paths::WINDOWS_TDT_CURRENT_SUBDIR
    ));
}

#[test]
fn macos_keeps_the_retired_bundle_until_the_current_is_verified_then_reclaims_it() {
    let temp = tempfile::tempdir().unwrap();
    // macOS reaches its temp folder through a link, which the confined delete refuses.
    let root = if cfg!(unix) {
        temp.path().canonicalize().unwrap()
    } else {
        temp.path().to_path_buf()
    };
    let root = root.as_path();
    let previous = root.join(model_paths::MACOS_TDT_PREVIOUS_SUBDIR);
    let current = root.join(model_paths::MACOS_TDT_CURRENT_SUBDIR);

    // Nothing installed: the current model is the download target and nothing is pending.
    assert_eq!(
        model_paths::macos_tdt_subdir_for_root(root),
        model_paths::MACOS_TDT_CURRENT_SUBDIR
    );
    assert!(!retired_model_cleanup::macos_tdt_replacement_pending_for_root(root));

    write_coreml_bundle(&previous);
    assert_eq!(
        model_paths::macos_tdt_subdir_for_root(root),
        model_paths::MACOS_TDT_PREVIOUS_SUBDIR
    );
    assert!(retired_model_cleanup::macos_tdt_replacement_pending_for_root(root));

    // A local current copy never displaces the retired bundle on its own, and the reclaim
    // refuses to run without the shared store's verification.
    write_coreml_bundle(&current);
    assert_eq!(
        model_paths::macos_tdt_subdir_for_root(root),
        model_paths::MACOS_TDT_PREVIOUS_SUBDIR
    );
    assert_eq!(
        retired_model_cleanup::reclaim_superseded_macos_tdt_for_root(root, false),
        None
    );
    assert!(previous.is_dir());

    assert!(retired_model_cleanup::reclaim_superseded_macos_tdt_for_root(root, true).is_some());
    assert!(!previous.exists());
    assert!(current.is_dir());
    assert!(!retired_model_cleanup::macos_tdt_replacement_pending_for_root(root));
    assert_eq!(
        model_paths::macos_tdt_subdir_for_root(root),
        model_paths::MACOS_TDT_CURRENT_SUBDIR
    );
}

#[test]
fn macos_current_readiness_uses_the_coreml_stage_layout() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(model_paths::MACOS_TDT_CURRENT_SUBDIR);
    write_coreml_bundle(&dir);
    assert!(model_paths::local_asr_ready(
        &dir,
        model_paths::MACOS_TDT_CURRENT_SUBDIR
    ));
    fs::remove_dir_all(dir.join("Joint.mlmodelc")).unwrap();
    assert!(!model_paths::local_asr_ready(
        &dir,
        model_paths::MACOS_TDT_CURRENT_SUBDIR
    ));
}

/// A new archive under an old id left the installed app without any model (30 December 2026): the
/// store called the old copy broken, and nothing offered the download.
#[cfg(not(target_os = "macos"))]
#[test]
fn an_installed_first_ultra_serves_while_the_new_one_is_on_offer() {
    use rightkit_dictation_models::ultra_model;
    assert_ne!(
        ultra_model::ULTRA_WINDOWS_ID,
        model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR
    );
    let spec = ultra_model::spec();
    assert!(spec
        .retired_store_ids
        .contains(&model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_windows_tdt(&root.join(model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR));
    fs::write(
        root.join(model_paths::WINDOWS_TDT_PREVIOUS_ACTIVATED_MARKER),
        b"verified\n",
    )
    .unwrap();
    assert_eq!(
        model_paths::windows_tdt_subdir_for_root(root),
        model_paths::WINDOWS_TDT_PREVIOUS_SUBDIR
    );
    assert!(retired_model_cleanup::windows_tdt_replacement_pending_for_root(root));
}
