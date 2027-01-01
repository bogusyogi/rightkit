//! OS-native OCR for the app, with a Windows-only PP-OCRv6 fallback.
//!
//! Routing, the native backends and the PP-OCRv6 pipeline are `rightkit-ocr`
//! (`Ocr`, native-first, ONNX fallback only when the native backend is unusable).
//! This crate keeps the app-owned parts: the model location in the app's model
//! store, the model lease and trusted-store verification, the refusal to load the
//! Windows ML system DLL, and the error texts.
//!
//! macOS has no fallback: Vision is a guaranteed OS framework, so only the Windows
//! dependency table enables `rightkit-ocr`'s `onnx` feature.

use image::RgbImage;
use rightkit_ocr::{BackendPreference, Ocr, OcrOptions};
#[cfg(windows)]
use rightkit_ocr::{ModelLeaseHook, OcrArtifactManifest, OnnxConfig};
#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;

/// Maps a rightkit-ocr error to the text the app has always returned.
/// Open a picture for text recognition. A transparent one is laid on a background its text shows on.
pub(crate) fn open_picture(path: &std::path::Path) -> image::ImageResult<RgbImage> {
    image::open(path).map(rightkit_ocr::flatten_to_rgb)
}

fn ocr_error_text(error: rightkit_ocr::OcrError) -> String {
    match error {
        rightkit_ocr::OcrError::Runtime(message) => message,
        other => other.to_string(),
    }
}

/// Is the OS-native OCR backend usable in this process?
///
/// Windows: false when no OCR language pack is installed. Reports the NATIVE backend
/// only, so a machine that would only succeed through the fallback is not healthy.
pub fn is_available() -> bool {
    Ocr::new(OcrOptions::new(BackendPreference::Auto)).is_available()
}

#[cfg(windows)]
fn verify_fallback_model_dir(model_dir: &Path) -> Result<(), String> {
    let spec = rightkit_models::suite::catalog::ocr_spec();
    let report = rightkit_models::suite::manifest::verify_dir(
        model_dir,
        &spec.expected_manifest(),
        rightkit_models::suite::manifest::VerifyMode::Full,
    );
    if report.is_ready() {
        Ok(())
    } else {
        let files = report
            .needed()
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Err(rightkit_ingest_protocol::host::host()
            .text
            .documents
            .ocr_model_unverified
            .replace("{files}", &files))
    }
}

/// The three files the PP-OCRv6 fallback needs, with the app's provisioning message.
#[cfg(windows)]
fn require_fallback_model_files(model_dir: &Path) -> Result<(), String> {
    for name in ["det.onnx", "rec.onnx", "en_dict.txt"] {
        let p = model_dir.join(name);
        if !p.exists() {
            return Err(rightkit_ingest_protocol::host::host()
                .text
                .documents
                .ocr_model_missing
                .replace("{path}", &p.display().to_string()));
        }
    }
    Ok(())
}

/// Model location for the Windows fallback: the shared RightKit model store, or, when the
/// caller injected a suite root, the store beneath it.
#[cfg(windows)]
fn default_model_dir(suite_root: Option<&Path>) -> PathBuf {
    let spec = rightkit_models::suite::catalog::ocr_spec();
    let models_root = match suite_root {
        Some(root) => rightkit_models::suite::paths::models_root_at(root),
        None => rightkit_models::suite::paths::models_root(),
    };
    if let Some(dir) = rightkit_models::suite::store::resolve_ready_dir(&models_root, &spec) {
        return dir;
    }

    models_root.join(spec.id)
}

/// Takes the app's model-store lease for the PP-OCRv6 family. rightkit-ocr calls
/// this before it verifies or opens any model file, so model GC cannot replace the
/// payload in between.
#[cfg(windows)]
#[derive(Debug)]
struct FallbackModelLease {
    model_dir: PathBuf,
    /// An injected suite root (tests); `None` uses the machine-wide Orthic Labs suite root.
    suite_root: Option<PathBuf>,
}

#[cfg(windows)]
impl ModelLeaseHook for FallbackModelLease {
    fn acquire_model_lease(
        &self,
        _paths: &[PathBuf],
    ) -> Result<Box<dyn std::any::Any + Send>, String> {
        crate::ort::bind_runtime(None).map_err(|e| {
            rightkit_ingest_protocol::host::host()
                .text
                .documents
                .ocr_runtime_missing
                .replace("{error}", &e.to_string())
        })?;
        let models_root = match &self.suite_root {
            Some(root) => rightkit_models::suite::paths::models_root_at(root),
            None => rightkit_models::suite::paths::models_root(),
        };
        let refs_dir = rightkit_models::suite::paths::model_refs_dir_at(&models_root);
        let _refs_guard = rightkit_models::suite::refs::acquire_registry(&refs_dir)?;
        rightkit_models::suite::refs::register_locked(
            &refs_dir,
            rightkit_ingest_protocol::host::host().licence.app_key,
            "pp-ocrv6",
        )?;
        let lease = match &self.suite_root {
            Some(root) => rightkit_models::suite::lease::try_acquire_at_root(
                root,
                "pp-ocrv6",
                rightkit_ingest_protocol::host::host().licence.app_key,
            )?,
            None => rightkit_models::suite::lease::ModelLease::try_acquire(
                "pp-ocrv6",
                rightkit_ingest_protocol::host::host().licence.app_key,
            )?,
        }
        .ok_or_else(|| {
            rightkit_ingest_protocol::host::host()
                .text
                .documents
                .ocr_model_in_use
                .to_string()
        })?;
        verify_fallback_model_dir(&self.model_dir)?;
        require_fallback_model_files(&self.model_dir)?;
        Ok(Box::new(lease))
    }
}

/// A loaded, warm OCR engine: native-first, with the lazy Windows PP-OCRv6 fallback.
///
/// Build once on a dedicated worker thread and reuse it; DirectML sessions are
/// GPU-state-bound.
pub struct OcrEngine {
    ocr: Ocr,
}

impl OcrEngine {
    /// Load from the default model directory. Never fails: native OCR needs no model
    /// files, and the fallback loads lazily.
    pub fn load_default() -> Result<Self, String> {
        Self::load(None)
    }

    /// As [`OcrEngine::load_default`], with the RightKit suite root injected: the fallback's
    /// model store and lease live beneath `suite_root` instead of the machine-wide root.
    /// Tests use this to stay out of the real per-user folders.
    pub fn load_in_suite(suite_root: &std::path::Path) -> Result<Self, String> {
        Self::load(Some(suite_root))
    }

    fn load(suite_root: Option<&std::path::Path>) -> Result<Self, String> {
        let options = OcrOptions::new(BackendPreference::Auto);
        #[cfg(windows)]
        let options = {
            let model_dir = default_model_dir(suite_root);
            options.with_onnx(
                OnnxConfig::new(model_dir.clone(), OcrArtifactManifest::pp_ocr_v6())
                    .with_lease_hook(Arc::new(FallbackModelLease {
                        model_dir,
                        suite_root: suite_root.map(Path::to_path_buf),
                    })),
            )
        };
        #[cfg(not(windows))]
        let _ = suite_root;
        Ok(OcrEngine {
            ocr: Ocr::new(options),
        })
    }

    /// OCR a pre-loaded RGB image; returns newline-joined text. The fallback engages
    /// only when the native backend is unusable; a per-image error propagates.
    pub fn run(&mut self, img: &RgbImage) -> Result<String, String> {
        let outcome = self
            .ocr
            .recognize_with_provenance(img)
            .map_err(ocr_error_text)?;
        if outcome.backend == rightkit_ocr::OcrBackend::Onnx {
            tracing::warn!(
                code = "windows_ocr_unavailable",
                backend = "pp-ocrv6",
                "Windows OCR unavailable; used the PP-OCRv6 fallback"
            );
        }
        Ok(outcome.text)
    }
}

#[cfg(test)]
mod tests {
    /// The canary's dark letters on a transparent page are read as they are on its white page.
    #[cfg(target_os = "macos")]
    #[test]
    fn dark_text_on_a_transparent_picture_is_read() {
        let page = image::load_from_memory(rightkit_ocr::canary_png())
            .unwrap()
            .into_luma8();
        let clear = image::RgbaImage::from_fn(page.width(), page.height(), |x, y| {
            image::Rgba([0, 0, 0, 255 - page.get_pixel(x, y).0[0]])
        });
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("clear.png");
        clear.save(&file).unwrap();

        let mut engine = super::OcrEngine::load_default().unwrap();
        let read = engine.run(&super::open_picture(&file).unwrap()).unwrap();
        assert!(!read.trim().is_empty());
    }
}
