//! Where an installed model is looked for: the injected app-data folder and nowhere else.
//!
//! One test, in its own process: the app-data root is injected once per process.

use std::path::Path;

use rightkit_dictation_models::{model_fetch, model_paths};

const MODEL: &str = "parakeet-unified-en-0.6b";

fn write_coreml_model(app_data: &Path) {
    let dir = app_data.join("models").join(MODEL);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pipeline.json"), b"{}").unwrap();
    std::fs::write(dir.join("vocab.txt"), b"a\n").unwrap();
    for stage in ["MelSpectrogram", "AudioEncoder", "TextDecoder", "Joint"] {
        std::fs::create_dir_all(dir.join(format!("{stage}.mlmodelc"))).unwrap();
    }
}

#[test]
fn models_resolve_from_app_data_only() {
    let app_data = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    assert!(rightkit_dictation_core::app_paths::set_app_data_root(
        app_data.path().to_path_buf()
    ));
    // The shell-to-engine channel must not redirect either resolver.
    std::env::set_var("RIGHTKIT_MODELS_DIR", other.path());
    write_coreml_model(other.path());

    assert_eq!(model_fetch::models_base(), app_data.path().join("models"));
    assert!(model_paths::resolve_model_dir(MODEL).is_none());

    write_coreml_model(app_data.path());
    assert_eq!(
        model_paths::resolve_model_dir(MODEL),
        Some(app_data.path().join("models").join(MODEL))
    );
    assert_eq!(
        model_paths::resolve_models_base(MODEL),
        app_data.path().join("models")
    );
}
