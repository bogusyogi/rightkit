use rightkit_onnx::ort;
use std::path::PathBuf;
use std::{fmt, rc::Rc};

use crate::error::Result;
use rightkit_onnx::ort::session::builder::SessionBuilder;
use rightkit_onnx::ort::session::builder::GraphOptimizationLevel;

#[cfg(feature = "directml")]
fn directml_execution_provider(device_id: Option<i32>) -> ort::ep::DirectML {
    let ep = ort::ep::DirectML::default();
    match device_id.filter(|id| *id >= 0) {
        Some(device_id) => ep.with_device_id(device_id),
        None => ep,
    }
}

/// XNNPACK pool size for a requested `intra_threads`: never zero.
#[cfg(feature = "xnnpack")]
fn xnnpack_pool_threads(intra_threads: usize) -> std::num::NonZeroUsize {
    std::num::NonZeroUsize::new(intra_threads).unwrap_or(std::num::NonZeroUsize::MIN)
}

// Hardware acceleration options. CPU is default and most reliable.
// GPU providers (CUDA, TensorRT, MIGraphX) offer 5-10x speedup but require specific hardware.
// All GPU providers automatically fall back to CPU if they fail.
//
// Note: CoreML EP currently runs slower than CPU for Parakeet models because
// the ONNX graphs have dynamic input shapes, preventing CoreML from building optimised
// execution plans for ANE/GPU. CoreML claims nodes but runs them on CPU with overhead.
//
// WebGPU is experimental and may produce incorrect results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecutionProvider {
    #[default]
    Cpu,
    #[cfg(feature = "cuda")]
    Cuda,
    #[cfg(feature = "tensorrt")]
    TensorRT,
    #[cfg(feature = "coreml")]
    CoreML,
    #[cfg(feature = "directml")]
    DirectML,
    #[cfg(feature = "migraphx")]
    MIGraphX,
    #[cfg(feature = "openvino")]
    OpenVINO,
    #[cfg(feature = "webgpu")]
    WebGPU,
    #[cfg(feature = "nnapi")]
    NNAPI,
    /// XNNPACK on top of the ORT CPU provider (ARM NEON kernels). Meant for Android; UNVERIFIED
    /// there. Needs a runtime built with the XNNPACK provider (check `rightkit_onnx::probe_providers`);
    /// when it cannot register, the session falls back to plain CPU like the other accelerators.
    /// The session intra-op pool is cut to one thread (XNNPACK has its own pool, sized from
    /// `intra_threads`).
    #[cfg(feature = "xnnpack")]
    Xnnpack,
}

#[derive(Clone)]
pub struct ModelConfig {
    pub execution_provider: ExecutionProvider,
    pub intra_threads: usize,
    /// Intra-op threads for the small sequential decoder/joint session, apart
    /// from the encoder's `intra_threads`. `None` uses `intra_threads`.
    pub decoder_intra_threads: Option<usize>,
    pub inter_threads: usize,
    pub configure: Option<Rc<dyn Fn(SessionBuilder) -> ort::Result<SessionBuilder>>>,
    /// Optional cache directory for compiled CoreML models. When set, avoids
    /// recompiling the ONNX-to-CoreML conversion on each session load (~5s).
    /// Only used when execution_provider is CoreML.
    pub coreml_cache_dir: Option<PathBuf>,
    pub device_id: Option<i32>,
    pub auxiliary_execution_provider: ExecutionProvider,
    pub optimization_level: GraphOptimizationLevel,
}

impl fmt::Debug for ModelConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelConfig")
            .field("execution_provider", &self.execution_provider)
            .field("intra_threads", &self.intra_threads)
            .field("decoder_intra_threads", &self.decoder_intra_threads)
            .field("inter_threads", &self.inter_threads)
            .field(
                "configure",
                &if self.configure.is_some() {
                    "<fn>"
                } else {
                    "None"
                },
            )
            .field("coreml_cache_dir", &self.coreml_cache_dir)
            .field("device_id", &self.device_id)
            .field(
                "auxiliary_execution_provider",
                &self.auxiliary_execution_provider,
            )
            .field("optimization_level", &self.optimization_level)
            .finish()
    }
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            execution_provider: ExecutionProvider::default(),
            intra_threads: 4,
            decoder_intra_threads: None,
            inter_threads: 1,
            configure: None,
            coreml_cache_dir: None,
            device_id: None,
            auxiliary_execution_provider: ExecutionProvider::Cpu,
            optimization_level: GraphOptimizationLevel::Level3,
        }
    }
}

impl ModelConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_execution_provider(mut self, provider: ExecutionProvider) -> Self {
        self.execution_provider = provider;
        self
    }

    pub fn with_intra_threads(mut self, threads: usize) -> Self {
        self.intra_threads = threads;
        self
    }

    pub fn with_inter_threads(mut self, threads: usize) -> Self {
        self.inter_threads = threads;
        self
    }

    pub fn with_custom_configure(
        mut self,
        configure: impl Fn(SessionBuilder) -> ort::Result<SessionBuilder> + 'static,
    ) -> Self {
        self.configure = Some(Rc::new(configure));
        self
    }

    /// Set cache directory for compiled CoreML models.
    /// Avoids ~5s recompilation on each session load.
    pub fn with_coreml_cache_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.coreml_cache_dir = Some(path.into());
        self
    }

    pub fn with_device_id(mut self, device_id: i32) -> Self {
        self.device_id = Some(device_id);
        self
    }

    pub fn with_auxiliary_execution_provider(mut self, provider: ExecutionProvider) -> Self {
        self.auxiliary_execution_provider = provider;
        self
    }

    pub fn with_optimization_level(mut self, level: GraphOptimizationLevel) -> Self {
        self.optimization_level = level;
        self
    }

    /// Intra-op thread count for the decoder/joint session only. `None` (the
    /// default) keeps it equal to `intra_threads`, as before.
    pub fn with_decoder_intra_threads(mut self, threads: usize) -> Self {
        self.decoder_intra_threads = Some(threads);
        self
    }

    /// Config for a decoder/joint session on the same provider as the encoder:
    /// `intra_threads` is replaced by `decoder_intra_threads` when that is set,
    /// otherwise the config is returned unchanged.
    pub(crate) fn decoder_config(&self) -> Self {
        let mut config = self.clone();
        if let Some(threads) = self.decoder_intra_threads {
            config.intra_threads = threads;
        }
        config
    }

    pub(crate) fn auxiliary_config(&self) -> Self {
        let mut config = self.decoder_config();
        config.execution_provider = self.auxiliary_execution_provider;
        config
    }

    pub(crate) fn apply_to_session_builder(
        &self,
        builder: SessionBuilder,
    ) -> Result<SessionBuilder> {
        #[cfg(any(
            feature = "cuda",
            feature = "tensorrt",
            feature = "coreml",
            feature = "directml",
            feature = "migraphx",
            feature = "openvino",
            feature = "webgpu",
            feature = "nnapi",
            feature = "xnnpack"
        ))]
        use rightkit_onnx::ort::ep::CPU as CPUExecutionProvider;
        let mut builder = builder
            .with_optimization_level(self.optimization_level)?
            .with_intra_threads(self.intra_threads)?
            .with_inter_threads(self.inter_threads)?;

        builder = match self.execution_provider {
            ExecutionProvider::Cpu => builder,

            #[cfg(feature = "cuda")]
            ExecutionProvider::Cuda => builder.with_execution_providers([
                ort::ep::CUDA::default().build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "tensorrt")]
            ExecutionProvider::TensorRT => builder.with_execution_providers([
                ort::ep::TensorRT::default().build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "coreml")]
            ExecutionProvider::CoreML => {
                use rightkit_onnx::ort::ep::coreml::{ComputeUnits, CoreML};
                let mut coreml = CoreML::default().with_compute_units(ComputeUnits::CPUAndGPU);

                if let Some(cache_dir) = &self.coreml_cache_dir {
                    coreml = coreml.with_model_cache_dir(cache_dir.to_string_lossy());
                }

                builder.with_execution_providers([
                    coreml.build(),
                    CPUExecutionProvider::default().build().error_on_failure(),
                ])?
            }

            #[cfg(feature = "directml")]
            ExecutionProvider::DirectML => builder.with_execution_providers([
                directml_execution_provider(self.device_id).build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "migraphx")]
            ExecutionProvider::MIGraphX => builder.with_execution_providers([
                ort::ep::MIGraphX::default().build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "openvino")]
            ExecutionProvider::OpenVINO => builder.with_execution_providers([
                ort::ep::OpenVINO::default().build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "webgpu")]
            ExecutionProvider::WebGPU => builder.with_execution_providers([
                ort::ep::WebGPU::default().build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "nnapi")]
            ExecutionProvider::NNAPI => builder.with_execution_providers([
                ort::ep::NNAPI::default().build(),
                CPUExecutionProvider::default().build().error_on_failure(),
            ])?,

            #[cfg(feature = "xnnpack")]
            ExecutionProvider::Xnnpack => builder
                .with_intra_op_spinning(false)?
                .with_intra_threads(1)?
                .with_execution_providers([
                    ort::ep::XNNPACK::default()
                        .with_intra_op_num_threads(xnnpack_pool_threads(self.intra_threads))
                        .build(),
                    CPUExecutionProvider::default().build().error_on_failure(),
                ])?,
        };

        if let Some(configure) = self.configure.as_ref() {
            builder = configure(builder)?;
        }

        Ok(builder)
    }
}

#[cfg(test)]
mod decoder_thread_tests {
    #[test]
    fn unset_decoder_threads_change_nothing() {
        use super::ModelConfig;
        let cfg = ModelConfig::new().with_intra_threads(6);
        assert_eq!(cfg.decoder_intra_threads, None);
        assert_eq!(cfg.decoder_config().intra_threads, 6);
        assert_eq!(cfg.auxiliary_config().intra_threads, 6);
    }

    #[test]
    fn decoder_threads_apply_to_decoder_only() {
        use super::ModelConfig;
        let cfg = ModelConfig::new()
            .with_intra_threads(8)
            .with_decoder_intra_threads(2);
        assert_eq!(cfg.intra_threads, 8);
        assert_eq!(cfg.decoder_config().intra_threads, 2);
        assert_eq!(cfg.auxiliary_config().intra_threads, 2);
        assert_eq!(
            cfg.decoder_config().execution_provider,
            cfg.execution_provider
        );
    }
}

#[cfg(test)]
mod xnnpack_tests {
    #![cfg(feature = "xnnpack")]
    use super::xnnpack_pool_threads;

    #[test]
    fn xnnpack_pool_is_never_zero() {
        assert_eq!(xnnpack_pool_threads(0).get(), 1);
        assert_eq!(xnnpack_pool_threads(1).get(), 1);
        assert_eq!(xnnpack_pool_threads(4).get(), 4);
    }
}
