//! ONNX Runtime for reframe, on RightKit's shared runtime (`rightkit-onnx`).
//!
//! RightKit owns dylib resolution (absolute paths only, the Windows `System32`
//! copy rejected — it hangs at session init), the app's own bundled runtime
//! ([`rightkit_onnx::bind_app_runtime`]), environment setup and execution-provider
//! sessions with an explicit CPU fallback. Reframe keeps the
//! `RIGHTKIT_ORT_DYLIB` / `RIGHTKIT_REFRAME_EP` overrides.

use crate::error::{ReframeError, Result};
use rightkit_onnx::ort::session::Session;
use rightkit_onnx::SessionOptions;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DYLIB_ENV: &str = "RIGHTKIT_ORT_DYLIB";

/// Resolve and configure the library. Each session calls this; bind_app_runtime remembers its first success.
pub fn configure() -> Result<PathBuf> {
    rightkit_onnx::bind_app_runtime()
        .map_err(|e| ReframeError::Ort(format!("{e}; set {DYLIB_ENV} to an absolute path")))
}

/// Execution provider actually bound to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionProvider {
    CoreMl,
    DirectMl,
    Cpu,
}

impl ExecutionProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            ExecutionProvider::CoreMl => "coreml",
            ExecutionProvider::DirectMl => "directml",
            ExecutionProvider::Cpu => "cpu",
        }
    }
    fn to_rightkit(self) -> rightkit_onnx::ExecutionProvider {
        match self {
            ExecutionProvider::CoreMl => rightkit_onnx::ExecutionProvider::CoreMl,
            ExecutionProvider::DirectMl => rightkit_onnx::ExecutionProvider::DirectMl,
            ExecutionProvider::Cpu => rightkit_onnx::ExecutionProvider::Cpu,
        }
    }
    fn from_rightkit(ep: rightkit_onnx::ExecutionProvider) -> Self {
        match ep {
            rightkit_onnx::ExecutionProvider::CoreMl => ExecutionProvider::CoreMl,
            rightkit_onnx::ExecutionProvider::DirectMl => ExecutionProvider::DirectMl,
            rightkit_onnx::ExecutionProvider::Cpu => ExecutionProvider::Cpu,
        }
    }
}

/// What was asked for versus what bound, for reports and the plan artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpReport {
    pub requested: ExecutionProvider,
    pub used: ExecutionProvider,
    /// Why the requested provider did not bind (empty when it did).
    pub fallback_reason: Option<String>,
    pub ort_dylib: String,
}

/// The platform's accelerator.
pub fn preferred_provider() -> ExecutionProvider {
    ExecutionProvider::from_rightkit(rightkit_onnx::ExecutionProvider::platform_accelerator())
}

/// Build a session on the preferred provider, falling back to CPU and saying so.
pub fn build_session(model: &Path) -> Result<(Session, EpReport)> {
    let dylib = configure()?;
    let requested = preferred_provider();
    let built = SessionOptions::new(requested.to_rightkit())
        .with_cpu_fallback(true)
        .build_from_file_reported(model)
        .map_err(|e| ReframeError::Ort(e.to_string()))?;
    let report = EpReport {
        requested,
        used: ExecutionProvider::from_rightkit(built.provider),
        fallback_reason: built.fallback,
        // The file name only: plan artifacts carry no install directory.
        ort_dylib: dylib
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    Ok((built.session, report))
}
