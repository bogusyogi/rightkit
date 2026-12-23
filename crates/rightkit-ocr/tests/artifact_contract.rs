#![cfg(feature = "onnx")]

use rightkit_ocr::{OcrArtifactManifest, OcrError, OcrProvenance};
use sha2::{Digest, Sha256};

#[test]
fn unresolved_ppocr_label_conflict_fails_closed() {
    let manifest = OcrArtifactManifest::characterized_windows_contract();
    assert!(matches!(
        manifest.provenance,
        OcrProvenance::Conflicting { .. }
    ));
    let error = manifest.validate_metadata().unwrap_err();
    assert!(matches!(error, OcrError::UnresolvedProvenance { .. }));
}

#[test]
fn provenance_resolution_requires_label_source_and_license() {
    let error = OcrArtifactManifest::characterized_windows_contract()
        .with_resolved_provenance("", "signed-catalog", "model-license-id")
        .unwrap_err();
    assert!(matches!(error, OcrError::InvalidProvenance));

    let error = OcrArtifactManifest::characterized_windows_contract()
        .with_resolved_provenance("authoritative-label", "signed-catalog", "")
        .unwrap_err();
    assert!(matches!(error, OcrError::InvalidProvenance));
}

#[test]
fn model_directory_must_be_absolute() {
    let manifest = OcrArtifactManifest::characterized_windows_contract()
        .with_resolved_provenance(
            "PP-OCR-authoritative",
            "signed-test-catalog",
            "model-license-id",
        )
        .unwrap();
    let error = manifest
        .validate_model_dir(std::path::Path::new("models/ocr"))
        .unwrap_err();
    assert!(matches!(error, OcrError::UnsafeArtifactPath { .. }));
}

#[test]
fn committed_fixture_bytes_match_characterization_digest() {
    use base64::Engine;
    let encoded = include_str!("fixtures/rightkit-ocr-parity.png.base64").trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    assert_eq!(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        OcrArtifactManifest::characterized_windows_contract().fixture_sha256
    );
}

#[test]
fn artifact_digest_mismatch_fails_before_ort_loading() {
    let root = std::env::temp_dir().join(format!("rightkit-ocr-artifacts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for name in ["det.onnx", "rec.onnx", "en_dict.txt"] {
        std::fs::write(root.join(name), b"wrong-artifact").unwrap();
    }
    let manifest = OcrArtifactManifest::characterized_windows_contract()
        .with_resolved_provenance(
            "PP-OCR-authoritative",
            "signed-test-catalog",
            "model-license-id",
        )
        .unwrap();
    let error = manifest.validate_model_dir(&root).unwrap_err();
    assert!(matches!(error, OcrError::DigestMismatch { .. }));
    std::fs::remove_dir_all(root).unwrap();
}
