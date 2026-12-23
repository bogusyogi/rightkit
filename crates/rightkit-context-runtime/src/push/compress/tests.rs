#![cfg(feature = "llmlingua-onnx")]

use super::*;

#[test]
fn token_chunks_cover_long_inputs_without_truncation() {
    let tokens: Vec<usize> = (0..1_025).collect();
    let chunks: Vec<Vec<usize>> = token_chunks(&tokens).map(|chunk| chunk.to_vec()).collect();
    assert_eq!(
        chunks.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![512, 512, 1]
    );
    assert_eq!(chunks.into_iter().flatten().collect::<Vec<_>>(), tokens);
}
// ------------------------------------------------------------------------
// Always-on tests (no 677MB model, no tokenizer.json required).
// These catch structural regressions in the pure algorithm pieces
// so CI fails loudly even when the parity test is skipped.
// ------------------------------------------------------------------------

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn softmax_keep_prob_picks_higher_logit() {
    // If keep-logit is much higher than drop-logit, keep-prob → 1.
    let p = softmax_keep_prob_two_class(&[-10.0, 10.0]);
    assert!(approx_eq(p, 1.0), "expected ~1.0, got {p}");
    // Symmetric.
    let p = softmax_keep_prob_two_class(&[10.0, -10.0]);
    assert!(approx_eq(p, 0.0), "expected ~0.0, got {p}");
    // Equal logits → 0.5.
    let p = softmax_keep_prob_two_class(&[1.5, 1.5]);
    assert!(approx_eq(p, 0.5), "expected 0.5, got {p}");
}

#[test]
fn softmax_keep_prob_numerically_stable_for_large_logits() {
    // Without subtract-max, exp(1000) overflows. With it, both inputs share
    // the same shift so the ratio is stable.
    let p = softmax_keep_prob_two_class(&[1000.0, 1001.0]);
    assert!(p > 0.0 && p < 1.0, "expected in (0,1), got {p}");
    // The logit-difference is 1, so keep-prob = e^1 / (1 + e^1) ≈ 0.7311.
    assert!(approx_eq(p, 0.731_058_6), "expected ~0.7311, got {p}");
}

#[test]
fn select_keep_indices_respects_rate() {
    // 10 tokens, all with equal keep-prob (no force). rate=0.5 → keep 5.
    let keep_prob = vec![0.5; 10];
    let force_mask = vec![false; 10];
    let kept = select_keep_indices(&keep_prob, &force_mask, 0.5);
    assert_eq!(kept.len(), 5);
}

#[test]
fn select_keep_indices_force_overrides_topk() {
    // 10 tokens, force-keep the lowest-3 by keep-prob. rate=0.5 → keep 5,
    // but 3 of those slots are forced; top-K fills the remaining 2 from
    // the non-forced set.
    // Initial keep_prob is descending: index 0 = 1.0, index 9 = 0.1.
    // Then we zero out indices 0..3 so the forced tokens have the LOWEST
    // keep-prob — they would never be picked by top-K alone, but the
    // force-mask keeps them anyway.
    let mut keep_prob: Vec<f32> = (0..10).map(|i| 1.0 - i as f32 * 0.1).collect();
    keep_prob[0] = 0.0;
    keep_prob[1] = 0.0;
    keep_prob[2] = 0.0;
    let force_mask = vec![
        true, true, true, false, false, false, false, false, false, false,
    ];
    let kept = select_keep_indices(&keep_prob, &force_mask, 0.5);
    assert!(kept.contains(&0), "forced token 0 must be kept");
    assert!(kept.contains(&1), "forced token 1 must be kept");
    assert!(kept.contains(&2), "forced token 2 must be kept");
    assert_eq!(kept.len(), 5, "rate=0.5 → 5 kept, got {kept:?}");
    // The 2 non-forced slots go to the highest remaining keep-prob tokens
    // (indexes 3 and 4 with probs 0.7 and 0.6).
    assert!(
        kept.contains(&3) && kept.contains(&4),
        "expected top-prob tokens 3 and 4 in {kept:?}"
    );
}

#[test]
fn select_keep_indices_force_exceeds_budget_shrinks_topk() {
    // 5 tokens, all forced. rate=0.5 → budget 3, but 5 forced → topk=0,
    // all 5 forced are kept (over budget, accepted for simplicity).
    let keep_prob = vec![0.1; 5];
    let force_mask = vec![true; 5];
    let kept = select_keep_indices(&keep_prob, &force_mask, 0.5);
    assert_eq!(kept.len(), 5);
}

#[test]
fn select_keep_indices_rate_zero_keeps_only_force() {
    // rate=0 → budget is clamped to 1; with no force, top-K picks 1 token.
    // With force, force wins.
    let keep_prob = vec![0.5; 5];
    let force_mask = vec![false, true, false, false, false];
    let kept = select_keep_indices(&keep_prob, &force_mask, 0.0);
    assert_eq!(kept, [1].into_iter().collect());
}

#[test]
fn select_keep_indices_empty_input() {
    let kept = select_keep_indices(&[], &[], 0.5);
    assert!(kept.is_empty());
}

#[test]
fn budget_compression_keeps_critical_lines_exactly() {
    let src = concat!(
        "This ordinary prose has enough words to be shortened substantially.\n",
        "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n",
        "See https://example.test/run/42 for details.\n",
        "```rust\nlet stable_id = 9;\n```\n",
        "More ordinary prose which should be compacted under a small budget.\n"
    );
    let result = compress_to_budget_with_options(src, 80, true);
    assert!(result.budget_met, "result: {result:?}");
    for critical in [
        "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n",
        "See https://example.test/run/42 for details.\n",
        "```rust\nlet stable_id = 9;\n```\n",
    ] {
        assert!(
            result.text.contains(critical),
            "missing {critical:?}: {}",
            result.text
        );
    }
}

#[test]
fn budget_compression_reports_protected_overflow_without_dropping() {
    let src = "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n";
    let result = compress_to_budget_with_options(src, 1, true);
    assert!(!result.budget_met);
    assert_eq!(result.text, src);
    assert!(result.protected_tokens > result.budget_tokens);
}

#[test]
fn rate_api_remains_independent_from_budget_path() {
    let src = "Ordinary prose remains on legacy rate semantics.";
    assert_eq!(compress(src, 1.0), compress_with_options(src, 1.0, false));
}

#[test]
fn drop_manifest_marks_identifier_and_error_loss_high_risk() {
    let manifest = drop_manifest(
        "Error: request_id=req_42 failed at workerTask 503\n",
        "summary\n",
    );
    assert_eq!(manifest.dropped_error_lines, 1);
    assert!(manifest.dropped_identifiers >= 2, "{manifest:?}");
    assert!(manifest.dropped_numeric_literals >= 1, "{manifest:?}");
    assert_eq!(manifest.risk, "high");
    assert!(drop_manifest_meta(&manifest).contains("risk=high"));
}

#[test]
fn resolve_asset_paths_default_dir_under_manifest() {
    // No env vars → both assets resolve to manifest/assets/llmlingua/{name}.
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (model, tok, default_dir) = resolve_asset_paths(&manifest, None, None);
    assert_eq!(default_dir, manifest.join("assets").join("llmlingua"));
    assert_eq!(model, default_dir.join("model.onnx"));
    assert_eq!(tok, default_dir.join("tokenizer.json"));
    // The default dir is built with PathBuf::join → native separators.
    // The string round-trips identically regardless of platform.
    let manifest_str = manifest.to_str().expect("manifest is valid UTF-8");
    let default_str = default_dir.to_str().expect("default_dir is valid UTF-8");
    assert!(
        default_str.contains(manifest_str),
        "default dir {default_str} should be under manifest {manifest_str}"
    );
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
