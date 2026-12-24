//! Voice activity over the whole file: Silero (the embedded model, CoreML on macOS, CPU on
//! Windows), or the energy and zero-crossing detector when Silero cannot load or run.

use rightkit_vad::{energy_scores, scores_to_spans, Span, VadConfig};

/// Which detector produced the spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadBackend {
    SileroCoreMl,
    SileroOrt,
    Energy,
}

impl VadBackend {
    /// Stable name, recorded in reports.
    pub fn name(self) -> &'static str {
        match self {
            VadBackend::SileroCoreMl => "silero-coreml",
            VadBackend::SileroOrt => "silero-onnx",
            VadBackend::Energy => "energy-zcr-fallback",
        }
    }
}

pub(crate) struct VadOutcome {
    pub spans: Vec<Span>,
    pub backend: VadBackend,
    /// Why Silero was not used, when `backend` is `Energy`.
    pub fallback_reason: Option<String>,
}

pub(crate) fn detect(samples: &[f32], cfg: &VadConfig) -> VadOutcome {
    let duration_ms = samples.len() as u64 * 1_000 / 16_000;
    match silero_scores(samples) {
        Ok((scores, backend)) => VadOutcome {
            spans: scores_to_spans(&scores, cfg, duration_ms),
            backend,
            fallback_reason: None,
        },
        Err(reason) => VadOutcome {
            spans: scores_to_spans(&energy_scores(samples), cfg, duration_ms),
            backend: VadBackend::Energy,
            fallback_reason: Some(reason),
        },
    }
}

/// The default options reset recurrent state after warm-up and leave Silero's own energy
/// fallback off: `detect` falls back itself, also when the runtime or a run fails.
#[cfg(any(target_os = "macos", windows))]
fn silero_scores(samples: &[f32]) -> Result<(Vec<f32>, VadBackend), String> {
    use rightkit_vad::{Backend, ExecutionProvider, SileroOptions, SpeechScorer, SILERO_VAD_16K};

    rightkit_onnx::bind_app_runtime()?;
    let options = SileroOptions {
        execution_provider: if cfg!(target_os = "macos") {
            ExecutionProvider::CoreMl
        } else {
            ExecutionProvider::Cpu
        },
        ..SileroOptions::default()
    };
    let (mut scorer, report) = SpeechScorer::from_bytes(SILERO_VAD_16K, options)
        .map_err(|e| format!("load Silero VAD: {e}"))?;
    let backend = match report.backend {
        #[cfg(windows)]
        Backend::SileroCpu => VadBackend::SileroOrt,
        #[cfg(target_os = "macos")]
        Backend::SileroCoreMl => VadBackend::SileroCoreMl,
        other => return Err(format!("unexpected VAD backend {}", other.name())),
    };
    let scores = scorer
        .scores(samples)
        .map_err(|e| format!("VAD run: {e}"))?;
    Ok((scores, backend))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn silero_scores(_samples: &[f32]) -> Result<(Vec<f32>, VadBackend), String> {
    Err("Silero VAD is only wired for macOS and Windows".to_string())
}
