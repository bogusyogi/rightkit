#![cfg(feature = "llmlingua-onnx")]

use super::*;

#[test]
fn rate_api_remains_independent_from_budget_path() {
    let src = "Ordinary prose remains on legacy rate semantics.";
    assert_eq!(compress(src, 1.0), compress_with_options(src, 1.0, false));
}

#[test]
fn resolve_asset_paths_env_var_overrides_default() {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // POSIX-style override (PathBuf handles separators correctly on both OSes).
    let (model, tok, default_dir) = resolve_asset_paths(
        &manifest,
        Some("/opt/llmlingua/model.onnx"),
        Some("/opt/llmlingua/tok.json"),
    );
    assert_eq!(model, std::path::PathBuf::from("/opt/llmlingua/model.onnx"));
    assert_eq!(tok, std::path::PathBuf::from("/opt/llmlingua/tok.json"));
    // default_dir is unchanged regardless of env override.
    assert_eq!(default_dir, manifest.join("assets").join("llmlingua"));
}

#[test]
fn resolve_asset_paths_windows_style_env_var_preserved() {
    // On Windows, a backslash-separated absolute path must come through
    // verbatim (PathBuf::from doesn't normalize env-var input; the user
    // gets exactly what they put in the env var). PathBuf::join, by
    // contrast, normalizes separators — that's the difference between
    // the "env var override" branch and the "default" branch.
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let win_model = r"C:\Users\test\llmlingua\model.onnx";
    let win_tok = r"C:\Users\test\llmlingua\tokenizer.json";
    let (model, tok, default_dir) = resolve_asset_paths(&manifest, Some(win_model), Some(win_tok));
    // The env-var input is preserved exactly. (On POSIX this test still
    // passes because PathBuf::from is a no-op on the input string —
    // there's no implicit separator conversion.)
    assert_eq!(model.as_os_str(), win_model);
    assert_eq!(tok.as_os_str(), win_tok);
    // The default-dir branch still goes through PathBuf::join, which
    // normalizes separators — that's the platform-correct behavior.
    let expected_default = manifest.join("assets").join("llmlingua");
    assert_eq!(default_dir, expected_default);
    // Sanity: the default dir, when stringified, contains the manifest path.
    assert!(
        default_dir
            .to_str()
            .unwrap()
            .contains(manifest.to_str().unwrap()),
        "default dir {} should contain manifest {}",
        default_dir.display(),
        manifest.display()
    );
}
