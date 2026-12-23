//! Local model cookbook primitives: hardware snapshot, runtime detection, and
//! fit scoring for local OpenAI-compatible endpoints.
//!
//! Gap: this workspace contains no on-device model weights or inference engine.
//! The bounded seam below therefore reports [`LocalInferenceError::NoLocalModelAvailable`]
//! until a real backend is supplied by a product-owned integration.
//!
//! Hardware fit and runtime detection come from `rightkit-models`. See README.md.

#![deny(unsafe_code)]

pub mod decision;
pub mod step;

pub use rightkit_models::hardware::{MemoryPressure, MemorySnapshot};
use rightkit_models::suite::lease::ResidencyEvent;
pub use rightkit_models::FitVerdict;
use rightkit_models::{
    detect_inference_runtimes, hardware::total_memory_bytes, FitConfidence, Gpu, Hardware,
    InferenceRuntime, ProbeFuture, ProbeRunner, TieredRequirements,
};
use rightkit_sandbox::execution::{CommandLaunchSpec, ProcessLaunchAdapter, ProcessLaunchContext};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Hard limits applied to a local inference request before a backend is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalInferenceLimits {
    /// Maximum number of input context tokens accepted by the seam.
    pub max_context_tokens: usize,
    /// Maximum number of output tokens a backend may be asked to produce.
    pub max_output_tokens: u32,
    /// Maximum wall-clock budget a backend may receive for one request.
    pub max_wall_clock: Duration,
}

impl Default for LocalInferenceLimits {
    fn default() -> Self {
        Self {
            max_context_tokens: 8_192,
            max_output_tokens: 1_024,
            max_wall_clock: Duration::from_secs(30),
        }
    }
}

/// The minimum input needed by the bounded local inference seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInferenceRequest {
    /// Text supplied to the local model.
    pub prompt: String,
    /// Caller-estimated token count for `prompt` and any retained context.
    pub context_tokens: usize,
    /// Requested output token budget.
    pub max_output_tokens: u32,
    /// Requested wall-clock budget for the backend operation.
    pub wall_clock: Duration,
}

/// A completed local inference result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInferenceResponse {
    /// Text produced by the backend.
    pub text: String,
    /// Number of output tokens reported by the backend, when known.
    pub output_tokens: Option<u32>,
}

/// Typed failures from the bounded local inference seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalInferenceError {
    /// No real model backend or weights are available in this workspace.
    NoLocalModelAvailable,
    /// The request's context exceeds the configured bound.
    ContextLengthExceeded { requested: usize, maximum: usize },
    /// The request's output budget exceeds the configured bound.
    TokenBudgetExceeded { requested: u32, maximum: u32 },
    /// The request's wall-clock budget exceeds the configured bound.
    WallClockExceeded {
        requested: Duration,
        maximum: Duration,
    },
    /// The supplied backend rejected an otherwise bounded request.
    Backend(String),
}

impl std::fmt::Display for LocalInferenceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLocalModelAvailable => formatter.write_str("no local model available"),
            Self::ContextLengthExceeded { requested, maximum } => write!(
                formatter,
                "local inference context length {requested} exceeds limit {maximum}"
            ),
            Self::TokenBudgetExceeded { requested, maximum } => write!(
                formatter,
                "local inference token budget {requested} exceeds limit {maximum}"
            ),
            Self::WallClockExceeded { requested, maximum } => write!(
                formatter,
                "local inference wall clock {requested:?} exceeds limit {maximum:?}"
            ),
            Self::Backend(message) => write!(formatter, "local inference backend: {message}"),
        }
    }
}

impl std::error::Error for LocalInferenceError {}

/// A real local inference implementation supplied by a product integration.
///
/// The seam passes only a pre-validated request to this trait, so a backend
/// cannot accidentally receive work beyond the configured context, token, or
/// wall-clock limits.
pub trait LocalInferenceBackend {
    /// Execute one bounded request.
    fn infer(
        &self,
        request: &LocalInferenceRequest,
    ) -> Result<LocalInferenceResponse, LocalInferenceError>;
}

/// Validate a request without invoking a model or backend.
pub fn validate_inference_request(
    request: &LocalInferenceRequest,
    limits: LocalInferenceLimits,
) -> Result<(), LocalInferenceError> {
    if request.context_tokens > limits.max_context_tokens {
        return Err(LocalInferenceError::ContextLengthExceeded {
            requested: request.context_tokens,
            maximum: limits.max_context_tokens,
        });
    }
    if request.max_output_tokens > limits.max_output_tokens {
        return Err(LocalInferenceError::TokenBudgetExceeded {
            requested: request.max_output_tokens,
            maximum: limits.max_output_tokens,
        });
    }
    if request.wall_clock > limits.max_wall_clock {
        return Err(LocalInferenceError::WallClockExceeded {
            requested: request.wall_clock,
            maximum: limits.max_wall_clock,
        });
    }
    Ok(())
}

/// Run a request through a backend only after all three bounds pass.
pub fn infer_with_backend<B: LocalInferenceBackend>(
    backend: &B,
    request: &LocalInferenceRequest,
    limits: LocalInferenceLimits,
) -> Result<LocalInferenceResponse, LocalInferenceError> {
    validate_inference_request(request, limits)?;
    backend.infer(request)
}

/// Report the explicit missing-model condition for the current workspace.
pub fn infer_local_model(
    request: &LocalInferenceRequest,
    limits: LocalInferenceLimits,
) -> Result<LocalInferenceResponse, LocalInferenceError> {
    validate_inference_request(request, limits)?;
    Err(LocalInferenceError::NoLocalModelAvailable)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HardwareReport {
    pub cpu_threads: usize,
    pub total_memory_mb: Option<u64>,
    #[serde(default)]
    pub gpu_devices: Vec<LocalGpuInfo>,
    #[serde(default)]
    pub gpu_notes: Vec<String>,
    #[serde(default)]
    pub runtimes: Vec<LocalRuntimeStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalGpuInfo {
    pub name: String,
    pub vendor: Option<String>,
    pub memory_mb: Option<u64>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalRuntimeStatus {
    pub id: String,
    pub name: String,
    pub detected: bool,
    pub version: Option<String>,
    pub install_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelCatalog {
    pub hardware: HardwareReport,
    #[serde(default)]
    pub recommendations: Vec<LocalModelRecommendation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelRecommendation {
    pub id: String,
    pub name: String,
    pub provider_runtime: String,
    pub model_slug: String,
    pub min_memory_mb: u64,
    pub recommended_memory_mb: u64,
    pub min_vram_mb: Option<u64>,
    pub recommended_vram_mb: Option<u64>,
    pub detected_vram_mb: Option<u64>,
    pub fit_confidence: String,
    pub quantization_notes: String,
    pub tool_call_reliability: String,
    pub fit: FitVerdict,
    pub fit_reason: String,
    pub endpoint_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRouteSuggestion {
    pub provider_id: String,
    pub display_name: String,
    pub base_url: String,
    pub model: String,
    pub api_key_required: bool,
    pub note: String,
}

/// Memory tier chosen at start from installed memory (LMD-1, C35).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryTier {
    /// Under 16 GB installed, including unknown memory: one generative model resident at a time.
    Gb8,
    /// 16 GB or more installed.
    Gb16Plus,
}

/// Installed memory at or above this selects [`MemoryTier::Gb16Plus`]. Set 1 GiB under 16 GiB
/// because a 16 GB machine reports slightly less than 16 GiB to some probes.
pub const TIER_16_MIN_MEMORY_BYTES: u64 = 15 * 1024 * 1024 * 1024;

/// Safety margin on the 8 GB tier: a resident model is admitted only if its resident size plus
/// this margin fits the measured headroom (the 5th percentile of free memory over a working day,
/// LMD-0 section 3). The margin is the larger of [`TIER_8_MARGIN_FLOOR_BYTES`] and
/// [`TIER_8_MARGIN_PERCENT`] of the headroom. Provisional until the Air day is measured.
pub const TIER_8_MARGIN_FLOOR_BYTES: u64 = 1024 * 1024 * 1024;
/// Share of the headroom kept free on the 8 GB tier; see [`TIER_8_MARGIN_FLOOR_BYTES`].
pub const TIER_8_MARGIN_PERCENT: u64 = 20;

/// The verdict of the tier rule for one resident model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "verdict")]
pub enum TierAdmission {
    Admitted,
    /// Resident size plus margin exceeds the headroom: the model belongs to the 16 GB tier.
    TooLargeForTier {
        resident_bytes: u64,
        margin_bytes: u64,
        headroom_bytes: u64,
    },
    /// No measured headroom, so the 8 GB tier cannot admit the model.
    HeadroomUnmeasured,
}

impl MemoryTier {
    /// Tier from installed memory in bytes; unknown memory is the 8 GB tier.
    pub fn from_total_memory_bytes(total: Option<u64>) -> Self {
        match total {
            Some(bytes) if bytes >= TIER_16_MIN_MEMORY_BYTES => Self::Gb16Plus,
            _ => Self::Gb8,
        }
    }

    /// Tier from a hardware report.
    pub fn from_report(report: &HardwareReport) -> Self {
        Self::from_total_memory_bytes(report.total_memory_mb.map(|mb| mb * 1024 * 1024))
    }

    /// True when only one generative model may be resident at a time (pass to
    /// `rightkit_models::suite::lease::try_acquire_residency`).
    pub fn single_generative(self) -> bool {
        matches!(self, Self::Gb8)
    }

    /// Margin kept free on this tier for a given headroom; zero on the 16 GB tier.
    pub fn margin_bytes(self, headroom_bytes: u64) -> u64 {
        match self {
            Self::Gb8 => {
                TIER_8_MARGIN_FLOOR_BYTES.max(headroom_bytes / 100 * TIER_8_MARGIN_PERCENT)
            }
            Self::Gb16Plus => 0,
        }
    }

    /// Apply the tier rule to one model's resident size. The 16 GB tier admits every model the
    /// catalog lists for it; the 8 GB tier admits one only when it fits the measured headroom
    /// with the margin.
    pub fn admit(self, resident_bytes: u64, headroom_bytes: Option<u64>) -> TierAdmission {
        if self == Self::Gb16Plus {
            return TierAdmission::Admitted;
        }
        let Some(headroom) = headroom_bytes else {
            return TierAdmission::HeadroomUnmeasured;
        };
        let margin = self.margin_bytes(headroom);
        if resident_bytes.saturating_add(margin) <= headroom {
            TierAdmission::Admitted
        } else {
            TierAdmission::TooLargeForTier {
                resident_bytes,
                margin_bytes: margin,
                headroom_bytes: headroom,
            }
        }
    }
}

/// What a decision asks the model to settle. Every kind picks from a closed list the caller
/// supplies, except `Slots`, which marks spans of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecisionKind {
    Intent,
    PolishRoute,
    KeepOrDelete,
    Slots,
    ToolPick,
    Destination,
    MailCategory,
}

/// Whether the answer may change anything. A shadow answer is logged beside what the code path
/// did and changes nothing. The default is `Shadow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecisionMode {
    #[default]
    Shadow,
    Live,
}

/// One typed request to the decision ladder (C36).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRequest {
    /// Caller's correlation id, echoed in the result.
    pub id: String,
    pub kind: DecisionKind,
    /// Text to decide on.
    pub input: String,
    /// The closed list a pick refers to, by index; empty for `Slots`.
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub mode: DecisionMode,
    /// The common request fields (RK-D1) and the work class, cost ceiling and deadline (RK-D22).
    #[serde(default)]
    pub budget: RequestBudget,
}

/// How urgent a request is and what it may spend (RK-D22). The resident's scheduler admits a request before it
/// loads anything and refuses it `busy` or `deadline_exceeded` rather than run it past these bounds. Every field
/// has a default, so a request written before 0.1.7 reads as tactical, unbounded and anonymous.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBudget {
    /// The calling app or component, as the host authenticated it (never a value the caller asserts alone).
    #[serde(default)]
    pub caller: String,
    #[serde(default)]
    pub work_class: WorkClass,
    /// Higher runs first within a work class.
    #[serde(default)]
    pub priority: u8,
    /// Milliseconds since the Unix epoch after which the answer is no use; past it the request is refused.
    #[serde(default)]
    pub deadline_ms: Option<u64>,
    /// What the request may spend.
    #[serde(default)]
    pub cost_ceiling: CostCeiling,
    /// The subject area, for routing and calibration (for example `mail`, `code`).
    #[serde(default)]
    pub domain: String,
}

/// The four work classes (RK-D22): a reflex answers within a frame, tactical within a task step, strategic may
/// take minutes, maintenance runs only when nothing else waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkClass {
    Reflex,
    #[default]
    Tactical,
    Strategic,
    Maintenance,
}

/// What one request may spend. `None` is no bound on that axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostCeiling {
    /// Compute time on this machine, in milliseconds.
    #[serde(default)]
    pub max_compute_ms: Option<u64>,
    /// Money a hand-up to a paid model may spend, in US cents.
    #[serde(default)]
    pub max_cloud_cents: Option<u64>,
}

/// A span of the request's input, in bytes, for a `Slots` decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotSpan {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// Act on the pick, or hand the request to the cloud agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecisionRoute {
    Act,
    Escalate,
}

/// One typed answer. By construction it holds no free text and no approval: a decision model
/// never approves and never writes text (C36). A pick is an index into the request's list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionResult {
    pub id: String,
    pub kind: DecisionKind,
    /// Index into `choices`; `None` for `Slots` or when nothing matched.
    pub pick: Option<usize>,
    #[serde(default)]
    pub slots: Vec<SlotSpan>,
    /// Calibrated probability the pick is right, in 0.0 to 1.0.
    pub confidence: f32,
    pub route: DecisionRoute,
}

/// Why a result does not match its request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionResultError {
    IdMismatch,
    KindMismatch,
    PickOutOfRange { pick: usize, choices: usize },
    ConfidenceOutOfRange,
    SlotOutOfRange,
    PickOnSlots,
}

impl std::fmt::Display for DecisionResultError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdMismatch => formatter.write_str("decision result id differs from request"),
            Self::KindMismatch => formatter.write_str("decision result kind differs from request"),
            Self::PickOutOfRange { pick, choices } => {
                write!(formatter, "decision pick {pick} outside {choices} choices")
            }
            Self::ConfidenceOutOfRange => {
                formatter.write_str("decision confidence outside 0.0 to 1.0")
            }
            Self::SlotOutOfRange => formatter.write_str("decision slot outside the input"),
            Self::PickOnSlots => formatter.write_str("a slots decision carries no pick"),
        }
    }
}

impl std::error::Error for DecisionResultError {}

impl DecisionResult {
    /// Check the result against the request it answers.
    pub fn validate(&self, request: &DecisionRequest) -> Result<(), DecisionResultError> {
        if self.id != request.id {
            return Err(DecisionResultError::IdMismatch);
        }
        if self.kind != request.kind {
            return Err(DecisionResultError::KindMismatch);
        }
        if !(self.confidence.is_finite() && (0.0..=1.0).contains(&self.confidence)) {
            return Err(DecisionResultError::ConfidenceOutOfRange);
        }
        if let Some(pick) = self.pick {
            if request.kind == DecisionKind::Slots {
                return Err(DecisionResultError::PickOnSlots);
            }
            if pick >= request.choices.len() {
                return Err(DecisionResultError::PickOutOfRange {
                    pick,
                    choices: request.choices.len(),
                });
            }
        }
        let length = request.input.len();
        if self
            .slots
            .iter()
            .any(|slot| slot.start > slot.end || slot.end > length)
        {
            return Err(DecisionResultError::SlotOutOfRange);
        }
        Ok(())
    }
}

impl MemoryTier {
    /// The tier for this machine, chosen once at start from installed memory (the report's
    /// `total_memory_mb` is the same figure). Memory the platform does not report is
    /// [`MemoryTier::Gb8`].
    pub fn detect() -> Self {
        Self::from_total_memory_bytes(total_memory_bytes())
    }
}

/// Samples needed before [`HeadroomTracker`] gives a figure; under this the 8 GB tier treats
/// headroom as unmeasured.
pub const HEADROOM_MIN_SAMPLES: usize = 30;
/// Samples [`HeadroomTracker`] keeps: a working day at one sample every five seconds.
pub const HEADROOM_SAMPLE_CAP: usize = 17_280;

/// Measured headroom for [`MemoryTier::admit`]: the 5th percentile of available memory over the
/// samples taken, so a model is admitted against the memory the machine has on a bad moment of
/// the day, not the average one (LMD-0 section 3). Feed it [`MemorySnapshot::available_bytes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadroomTracker {
    samples: std::collections::VecDeque<u64>,
}

impl HeadroomTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one available-memory sample; the oldest is dropped past [`HEADROOM_SAMPLE_CAP`].
    pub fn record(&mut self, available_bytes: u64) {
        if self.samples.len() >= HEADROOM_SAMPLE_CAP {
            self.samples.pop_front();
        }
        self.samples.push_back(available_bytes);
    }

    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// The 5th percentile (nearest rank) of the samples, or `None` under
    /// [`HEADROOM_MIN_SAMPLES`]. Pass the result to [`MemoryTier::admit`].
    pub fn headroom_bytes(&self) -> Option<u64> {
        if self.samples.len() < HEADROOM_MIN_SAMPLES {
            return None;
        }
        let mut sorted: Vec<u64> = self.samples.iter().copied().collect();
        sorted.sort_unstable();
        let rank = (sorted.len() * 5).div_ceil(100).max(1);
        sorted.get(rank - 1).copied()
    }
}

/// How long a model may sit unused before it is unloaded. Provisional until a working day is
/// measured.
pub const DEFAULT_IDLE_UNLOAD: Duration = Duration::from_secs(300);

/// Why a model is being loaded; each maps to a residency journal event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadKind {
    /// First load by this process.
    ColdStart,
    /// Loaded again after an idle unload.
    Reload,
    /// Loaded again after a memory-pressure unload, with the pressure back to normal.
    PressureRecovery,
}

impl LoadKind {
    /// The journal event to record for this load
    /// (`rightkit_models::suite::lease::record_residency_at_root`).
    pub fn event(self) -> ResidencyEvent {
        match self {
            Self::ColdStart => ResidencyEvent::ColdStart,
            Self::Reload => ResidencyEvent::Reload,
            Self::PressureRecovery => ResidencyEvent::PressureRecovery,
        }
    }
}

/// Why a resident model is being unloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnloadReason {
    Idle,
    MemoryPressure,
}

impl UnloadReason {
    /// The journal event to record for this unload.
    pub fn event(self) -> ResidencyEvent {
        match self {
            Self::Idle => ResidencyEvent::IdleUnload,
            Self::MemoryPressure => ResidencyEvent::PressureUnload,
        }
    }
}

/// What a request for a model should do first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadDecision {
    /// Already loaded in this process; the request began a use.
    AlreadyResident,
    /// Take the residency lease, load, then call [`ResidencyTracker::loaded`].
    Load(LoadKind),
    /// The machine is under memory pressure: do not load now; the caller answers without the
    /// model or retries later.
    Deferred { pressure: MemoryPressure },
}

/// Load-on-demand and unload-when-idle bookkeeping for one model in one process. It holds time
/// and memory pressure as inputs and does no loading, so the host owns the lease and the weights:
/// ask [`ResidencyTracker::request`], act on the answer, call `loaded`, bracket each use with
/// the request and [`ResidencyTracker::end_use`], and poll [`ResidencyTracker::unload_due`].
/// Several callers in one process share the one resident copy; the lease
/// (`rightkit_models::suite::lease::try_acquire_residency`) shares it across processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidencyTracker {
    idle_after: Duration,
    resident: bool,
    ever_loaded: bool,
    unloaded_for_pressure: bool,
    active: u32,
    last_used: Option<Instant>,
}

impl ResidencyTracker {
    pub fn new(idle_after: Duration) -> Self {
        Self {
            idle_after,
            resident: false,
            ever_loaded: false,
            unloaded_for_pressure: false,
            active: 0,
            last_used: None,
        }
    }

    pub fn is_resident(&self) -> bool {
        self.resident
    }

    /// Uses begun and not yet ended.
    pub fn active_uses(&self) -> u32 {
        self.active
    }

    /// A caller wants the model. Resident: the use begins. Not resident and the machine is under
    /// pressure: deferred. Otherwise the answer says what kind of load to perform; nothing is
    /// marked resident until [`ResidencyTracker::loaded`].
    pub fn request(&mut self, now: Instant, pressure: MemoryPressure) -> LoadDecision {
        if self.resident {
            self.active = self.active.saturating_add(1);
            self.last_used = Some(now);
            return LoadDecision::AlreadyResident;
        }
        if pressure != MemoryPressure::Normal {
            return LoadDecision::Deferred { pressure };
        }
        LoadDecision::Load(if self.unloaded_for_pressure {
            LoadKind::PressureRecovery
        } else if self.ever_loaded {
            LoadKind::Reload
        } else {
            LoadKind::ColdStart
        })
    }

    /// The host finished the load a [`LoadDecision::Load`] asked for; the use begins. A load that
    /// failed is simply not reported, and the tracker stays as it was.
    pub fn loaded(&mut self, now: Instant) {
        self.resident = true;
        self.ever_loaded = true;
        self.unloaded_for_pressure = false;
        self.active = self.active.saturating_add(1);
        self.last_used = Some(now);
    }

    /// A use ended; the idle clock restarts.
    pub fn end_use(&mut self, now: Instant) {
        self.active = self.active.saturating_sub(1);
        self.last_used = Some(now);
    }

    /// Whether the model should be unloaded now: never while a use is active; under any memory
    /// pressure, [`UnloadReason::MemoryPressure`]; unused for `idle_after`, [`UnloadReason::Idle`].
    pub fn unload_due(&self, now: Instant, pressure: MemoryPressure) -> Option<UnloadReason> {
        if !self.resident || self.active > 0 {
            return None;
        }
        if pressure != MemoryPressure::Normal {
            return Some(UnloadReason::MemoryPressure);
        }
        let last = self.last_used?;
        (now.saturating_duration_since(last) >= self.idle_after).then_some(UnloadReason::Idle)
    }

    /// The host unloaded the model and dropped its lease.
    pub fn unloaded(&mut self, reason: UnloadReason) {
        self.resident = false;
        self.active = 0;
        self.unloaded_for_pressure = reason == UnloadReason::MemoryPressure;
    }
}

impl Default for ResidencyTracker {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_UNLOAD)
    }
}

/// Probe hardware through the caller-owned confined process adapter.
///
/// The probing, parsing and de-duplication are `rightkit-models`
/// ([`Hardware::probe_with_runner`], [`detect_inference_runtimes`]); every
/// child they ask for is launched through `adapter`, so daemon callers never
/// start nvidia-smi, wmic, system_profiler or a runtime `--version` directly.
pub async fn probe_hardware_with_adapter(
    adapter: &dyn ProcessLaunchAdapter,
    context: &ProcessLaunchContext,
) -> HardwareReport {
    let runner = AdapterProbeRunner { adapter, context };
    let (hardware, runtimes) = tokio::join!(
        Hardware::probe_with_runner(&runner),
        detect_inference_runtimes(&runner),
    );
    let gpu_devices: Vec<LocalGpuInfo> = hardware.gpus.iter().map(local_gpu_info).collect();
    HardwareReport {
        cpu_threads: std::thread::available_parallelism()
            .map(|threads| threads.get())
            .unwrap_or(1),
        total_memory_mb: total_memory_bytes().map(|bytes| bytes / (1024 * 1024)),
        gpu_notes: gpu_notes(&gpu_devices),
        gpu_devices,
        runtimes: local_runtime_statuses(runtimes),
    }
}

/// the host app's wiring of RightKit's [`ProbeRunner`] onto the sandboxed
/// process adapter. Each probe is bounded by [`PROBE_IO_BUDGET`].
struct AdapterProbeRunner<'a> {
    adapter: &'a dyn ProcessLaunchAdapter,
    context: &'a ProcessLaunchContext,
}

impl ProbeRunner for AdapterProbeRunner<'_> {
    fn run<'a>(&'a self, program: &'a str, args: &'a [&'a str]) -> ProbeFuture<'a> {
        Box::pin(async move {
            probe_text_with_adapter(
                self.adapter,
                self.context,
                program,
                args.iter().map(|arg| (*arg).to_string()).collect(),
            )
            .await
        })
    }
}

/// Thin adapter from RightKit's `Gpu` to the host app's wire model; `source` is inferred from the
/// GPU backend (RightKit does not report the probe that produced the figure).
fn local_gpu_info(gpu: &Gpu) -> LocalGpuInfo {
    let cuda = gpu.backends.iter().any(|backend| backend == "cuda");
    let metal = gpu.backends.iter().any(|backend| backend == "metal");
    LocalGpuInfo {
        name: gpu.name.clone(),
        vendor: gpu_vendor(&gpu.name).or_else(|| cuda.then(|| "NVIDIA".to_string())),
        memory_mb: gpu.vram_gb.map(|gb| (gb * 1024.0).round() as u64),
        source: if cuda {
            "nvidia-smi"
        } else if metal {
            "system_profiler SPDisplaysDataType"
        } else {
            "wmic Win32_VideoController"
        }
        .to_string(),
    }
}

fn local_runtime_statuses(runtimes: Vec<InferenceRuntime>) -> Vec<LocalRuntimeStatus> {
    let mut statuses: Vec<LocalRuntimeStatus> = runtimes
        .into_iter()
        .map(|runtime| LocalRuntimeStatus {
            id: runtime.id,
            name: runtime.name,
            detected: runtime.detected,
            version: runtime.version,
            install_hint: runtime.install_hint,
        })
        .collect();
    // LM Studio has no `--version` probe (RightKit omits it too); the catalog
    // lists it so the UI can point at its local server.
    statuses.push(LocalRuntimeStatus {
        id: "lm-studio".into(),
        name: "LM Studio".into(),
        detected: false,
        version: None,
        install_hint: "Start LM Studio's local server and probe http://127.0.0.1:1234/v1/models."
            .into(),
    });
    statuses
}

/// Wall-clock bound for one discovery probe's read+wait phase. Machine
/// probes (wmic, nvidia-smi, runtime --version) are best-effort; a hung or
/// wedged child must not stall the daemon's hardware/catalog responses.
const PROBE_IO_BUDGET: Duration = Duration::from_millis(1200);

async fn probe_text_with_adapter(
    adapter: &dyn ProcessLaunchAdapter,
    context: &ProcessLaunchContext,
    program: &str,
    argv: Vec<String>,
) -> Option<(String, i32)> {
    let spec = CommandLaunchSpec {
        program: program.to_string(),
        argv,
        cwd: context.workspace_root.clone(),
        context: context.clone(),
        env: Vec::new(),
    };
    let mut child = adapter.spawn(spec).await.ok()?;
    let mut stderr = child.take_stderr();
    if let Some(mut stderr) = stderr.take() {
        tokio::spawn(async move {
            let mut buffer = [0u8; 8192];
            loop {
                match tokio::io::AsyncReadExt::read(&mut stderr, &mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
    }
    let mut stdout = match child.take_stdout() {
        Some(stdout) => stdout,
        None => {
            let _ = child.cancel().await;
            return None;
        }
    };
    let read = async {
        let mut bytes = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut bytes)
            .await
            .ok()?;
        Some(bytes)
    };
    let bytes = match tokio::time::timeout(PROBE_IO_BUDGET, read).await {
        Ok(Some(bytes)) => bytes,
        _ => {
            let _ = child.cancel().await;
            return None;
        }
    };
    match tokio::time::timeout(PROBE_IO_BUDGET, child.wait()).await {
        Ok(Ok(status)) => Some((String::from_utf8_lossy(&bytes).trim().to_string(), status)),
        _ => {
            let _ = child.cancel().await;
            None
        }
    }
}

/// The base URLs the catalog points at, one per local runtime (Ollama, LM Studio, llama.cpp). A
/// discovery probe with no candidates of its own tries these.
pub const LOCAL_SERVER_ENDPOINTS: [&str; 3] = [
    "http://127.0.0.1:11434/v1",
    "http://127.0.0.1:1234/v1",
    "http://127.0.0.1:8080/v1",
];

pub fn model_catalog(hardware: HardwareReport) -> LocalModelCatalog {
    let candidates = [
        (
            "qwen2.5-coder-7b",
            "Qwen2.5 Coder 7B Instruct",
            "ollama",
            "qwen2.5-coder:7b",
            8192,
            16384,
            Some(6144),
            Some(8192),
            LOCAL_SERVER_ENDPOINTS[0],
        ),
        (
            "qwen2.5-coder-14b",
            "Qwen2.5 Coder 14B Instruct",
            "ollama",
            "qwen2.5-coder:14b",
            16384,
            32768,
            Some(10240),
            Some(16384),
            LOCAL_SERVER_ENDPOINTS[0],
        ),
        (
            "deepseek-coder-v2-lite",
            "DeepSeek Coder V2 Lite",
            "lm-studio",
            "deepseek-coder-v2-lite-instruct",
            12288,
            24576,
            Some(8192),
            Some(12288),
            LOCAL_SERVER_ENDPOINTS[1],
        ),
        (
            "llama-cpp-coder-7b",
            "Open coding 7B GGUF via llama.cpp",
            "llama.cpp",
            "local-coder-7b",
            8192,
            16384,
            Some(4096),
            Some(8192),
            LOCAL_SERVER_ENDPOINTS[2],
        ),
    ];
    let detected_vram_mb = hardware
        .gpu_devices
        .iter()
        .filter_map(|gpu| gpu.memory_mb)
        .max();

    let recommendations = candidates
        .into_iter()
        .map(
            |(
                id,
                name,
                runtime,
                slug,
                min_memory_mb,
                recommended_memory_mb,
                min_vram_mb,
                recommended_vram_mb,
                endpoint,
            )| {
                let (fit, fit_reason, fit_confidence) = fit_for_resources(
                    hardware.total_memory_mb,
                    detected_vram_mb,
                    min_memory_mb,
                    recommended_memory_mb,
                    min_vram_mb,
                    recommended_vram_mb,
                );
                LocalModelRecommendation {
                    id: id.to_string(),
                    name: name.to_string(),
                    provider_runtime: runtime.to_string(),
                    model_slug: slug.to_string(),
                    min_memory_mb,
                    recommended_memory_mb,
                    min_vram_mb,
                    recommended_vram_mb,
                    detected_vram_mb,
                    fit_confidence,
                    quantization_notes: quantization_notes(min_vram_mb, recommended_vram_mb),
                    tool_call_reliability: tool_call_reliability(runtime, slug),
                    fit,
                    fit_reason,
                    endpoint_hint: endpoint.to_string(),
                }
            },
        )
        .collect();

    LocalModelCatalog {
        hardware,
        recommendations,
    }
}

pub fn provider_route_suggestion(
    provider_id: impl Into<String>,
    base_url: impl Into<String>,
    model: impl Into<String>,
) -> ProviderRouteSuggestion {
    let provider_id = provider_id.into();
    let base_url = base_url.into();
    let model = model.into();
    ProviderRouteSuggestion {
        display_name: format!("Local: {model}"),
        provider_id,
        base_url,
        model,
        api_key_required: false,
        note: "Use this as an OpenAI-compatible provider route after confirming /v1/models health."
            .to_string(),
    }
}

/// Tiered RAM+VRAM verdict, computed by `rightkit_models::Hardware::tiered_fit` (the MB figures
/// are converted to the GB it takes).
fn fit_for_resources(
    total_memory_mb: Option<u64>,
    detected_vram_mb: Option<u64>,
    min_memory_mb: u64,
    recommended_memory_mb: u64,
    min_vram_mb: Option<u64>,
    recommended_vram_mb: Option<u64>,
) -> (FitVerdict, String, String) {
    let gb = |mb: u64| mb as f64 / 1024.0;
    let host = Hardware {
        memory_gb: total_memory_mb.map(gb),
        gpus: detected_vram_mb
            .map(|mb| Gpu {
                name: String::new(),
                vram_gb: Some(gb(mb)),
                unified: false,
                // The raw MiB keeps exact fit checks; no probe named it.
                vram_mib: Some(mb),
                source: None,
                backends: Vec::new(),
            })
            .into_iter()
            .collect(),
        ..Hardware::default()
    };
    let fit = host.tiered_fit(&TieredRequirements {
        min_memory_gb: gb(min_memory_mb),
        recommended_memory_gb: gb(recommended_memory_mb),
        min_vram_gb: min_vram_mb.map(gb),
        recommended_vram_gb: recommended_vram_mb.map(gb),
    });
    let confidence = match fit.confidence {
        FitConfidence::High => "high",
        FitConfidence::Medium => "medium",
        FitConfidence::Low => "low",
    };
    (fit.verdict, fit.reason, confidence.to_string())
}

fn quantization_notes(min_vram_mb: Option<u64>, recommended_vram_mb: Option<u64>) -> String {
    match (min_vram_mb, recommended_vram_mb) {
        (Some(minimum), Some(recommended)) => format!(
            "Plan for quantized local weights: about {minimum} MB VRAM minimum, {recommended} MB preferred for smoother GPU offload."
        ),
        _ => "Quantization target depends on the server/model file; verify the runtime's memory estimate before loading.".to_string(),
    }
}

fn tool_call_reliability(runtime: &str, slug: &str) -> String {
    format!(
        "{runtime} route for {slug}: use an OpenAI-compatible server with tool-call/JSON support enabled; smaller local models may need retries or stricter schemas."
    )
}

fn gpu_notes(devices: &[LocalGpuInfo]) -> Vec<String> {
    if devices.is_empty() {
        return vec![
            "No GPU/VRAM details were detected. Local models can still run on CPU, but GPU offload should be verified manually.".to_string(),
        ];
    }
    devices
        .iter()
        .map(|gpu| match gpu.memory_mb {
            Some(memory) => format!(
                "{} reports {} MB VRAM via {}.",
                gpu.name, memory, gpu.source
            ),
            None => format!(
                "{} was detected via {}, but VRAM was not reported.",
                gpu.name, gpu.source
            ),
        })
        .collect()
}

fn gpu_vendor(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("rtx") {
        Some("NVIDIA".to_string())
    } else if lower.contains("amd") || lower.contains("radeon") {
        Some("AMD".to_string())
    } else if lower.contains("intel") || lower.contains("arc") {
        Some("Intel".to_string())
    } else if lower.contains("apple") {
        Some("Apple".to_string())
    } else {
        None
    }
}

/// The rank every host app registers the intelligence resident at. One hosting rule covers the
/// Membrane resident, the intelligence resident and the device circle host (`docs/SERVICE-HOSTING.md`,
/// confirmed by Adrian on 7 December 2026, row H-2): the first app to start the resident owns it and
/// nothing takes over. `rightkit-daemon` asks for a takeover only against a strictly lower rank, so
/// with every host at 0 none is ever asked for. The service's `known_roles` is empty or maps every
/// role to this value, so a peer that writes no rank never resolves to a different one. This
/// withdraws the OD1 host rank (Pulse 0, HeardRight 1, CodeRight 2, MailRight 3).
pub const RESIDENT_HOST_RANK: u8 = 0;

/// Who hosts the intelligence resident (row H-1). `host` is `pulse`, `coderight`, `heardright`,
/// `mailright`, another app's id, or `none`, the same values every shared resident's status uses;
/// `persistent` is true only on the always-on computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResidentHostStatus {
    pub host: String,
    pub persistent: bool,
}

impl ResidentHostStatus {
    pub const NONE: &'static str = "none";

    /// No app hosts the resident.
    pub fn unhosted() -> ResidentHostStatus {
        ResidentHostStatus {
            host: Self::NONE.to_string(),
            persistent: false,
        }
    }

    /// `host` is `none` or an app id: 1 to 32 of `a-z`, `0-9`, `-`, not starting or ending with `-`.
    pub fn host_is_valid(&self) -> bool {
        let bytes = self.host.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 32
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            && bytes.first() != Some(&b'-')
            && bytes.last() != Some(&b'-')
    }
}

/// The errors the resident returns (RK-D1). There is no `host_handoff`: with no takeover it has no
/// producer. A caller that finds the host gone retries once only for a read or a request it knows
/// was not sent; anything else comes back as uncertain and is settled by a read-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResidentError {
    Busy,
    DeadlineExceeded,
    Unavailable,
}

impl std::fmt::Display for ResidentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Busy => "busy",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::Unavailable => "unavailable",
        })
    }
}

impl std::error::Error for ResidentError {}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubBackend {
        calls: std::cell::Cell<usize>,
    }

    impl LocalInferenceBackend for StubBackend {
        fn infer(
            &self,
            request: &LocalInferenceRequest,
        ) -> Result<LocalInferenceResponse, LocalInferenceError> {
            self.calls.set(self.calls.get() + 1);
            Ok(LocalInferenceResponse {
                text: request.prompt.clone(),
                output_tokens: Some(1),
            })
        }
    }

    fn bounded_request() -> LocalInferenceRequest {
        LocalInferenceRequest {
            prompt: "hello".into(),
            context_tokens: 4,
            max_output_tokens: 2,
            wall_clock: Duration::from_secs(1),
        }
    }

    #[test]
    fn bounds_are_rejected_before_stub_backend_work_starts() {
        let backend = StubBackend {
            calls: std::cell::Cell::new(0),
        };
        let limits = LocalInferenceLimits {
            max_context_tokens: 4,
            max_output_tokens: 2,
            max_wall_clock: Duration::from_secs(1),
        };
        for request in [
            LocalInferenceRequest {
                context_tokens: 5,
                ..bounded_request()
            },
            LocalInferenceRequest {
                max_output_tokens: 3,
                ..bounded_request()
            },
            LocalInferenceRequest {
                wall_clock: Duration::from_secs(2),
                ..bounded_request()
            },
        ] {
            assert!(infer_with_backend(&backend, &request, limits).is_err());
            assert_eq!(backend.calls.get(), 0);
        }
    }

    #[test]
    fn missing_model_is_a_typed_error_after_preflight() {
        let error = infer_local_model(
            &bounded_request(),
            LocalInferenceLimits {
                max_context_tokens: 4,
                max_output_tokens: 2,
                max_wall_clock: Duration::from_secs(1),
            },
        )
        .expect_err("this workspace has no model weights");
        assert_eq!(error, LocalInferenceError::NoLocalModelAvailable);
    }

    #[test]
    fn catalog_marks_unknown_when_memory_is_unknown() {
        let hardware = HardwareReport {
            cpu_threads: 8,
            total_memory_mb: None,
            gpu_devices: Vec::new(),
            gpu_notes: Vec::new(),
            runtimes: Vec::new(),
        };
        let catalog = model_catalog(hardware);
        assert!(catalog
            .recommendations
            .iter()
            .all(|model| model.fit == FitVerdict::Unknown));
    }

    #[test]
    fn provider_suggestion_is_openai_compatible_and_keyless() {
        let suggestion = provider_route_suggestion(
            "ollama-local",
            "http://127.0.0.1:11434/v1",
            "qwen2.5-coder:7b",
        );
        assert!(!suggestion.api_key_required);
        assert_eq!(suggestion.base_url, "http://127.0.0.1:11434/v1");
    }

    #[test]
    fn rightkit_gpu_maps_to_local_gpu_info() {
        let nvidia = local_gpu_info(&Gpu {
            name: "NVIDIA GeForce RTX 4080".into(),
            vram_gb: Some(16.0),
            unified: false,
            backends: vec!["cuda".into(), "vulkan".into()],
            vram_mib: None,
            source: None,
        });
        assert_eq!(nvidia.vendor.as_deref(), Some("NVIDIA"));
        assert_eq!(nvidia.memory_mb, Some(16384));
        assert_eq!(nvidia.source, "nvidia-smi");
        let apple = local_gpu_info(&Gpu {
            name: "Apple M3".into(),
            vram_gb: None,
            unified: true,
            backends: vec!["metal".into()],
            vram_mib: None,
            source: None,
        });
        assert_eq!(apple.vendor.as_deref(), Some("Apple"));
        assert_eq!(apple.memory_mb, None);
    }

    #[test]
    fn runtime_statuses_keep_lm_studio_entry_last() {
        let statuses = local_runtime_statuses(vec![InferenceRuntime {
            id: "ollama".into(),
            name: "Ollama".into(),
            detected: true,
            version: Some("0.5.0".into()),
            install_hint: "hint".into(),
        }]);
        assert_eq!(statuses.len(), 2);
        assert!(statuses[0].detected);
        assert_eq!(statuses[1].id, "lm-studio");
        assert!(!statuses[1].detected);
    }

    #[test]
    fn catalog_includes_detected_vram_and_confidence() {
        let hardware = HardwareReport {
            cpu_threads: 12,
            total_memory_mb: Some(32768),
            gpu_devices: vec![LocalGpuInfo {
                name: "NVIDIA GeForce RTX 4080".to_string(),
                vendor: Some("NVIDIA".to_string()),
                memory_mb: Some(16376),
                source: "fixture".to_string(),
            }],
            gpu_notes: Vec::new(),
            runtimes: Vec::new(),
        };
        let catalog = model_catalog(hardware);
        let qwen_7b = catalog
            .recommendations
            .iter()
            .find(|model| model.id == "qwen2.5-coder-7b")
            .unwrap();
        assert_eq!(qwen_7b.detected_vram_mb, Some(16376));
        assert_eq!(qwen_7b.fit_confidence, "high");
        assert!(qwen_7b.quantization_notes.contains("VRAM"));
        assert!(qwen_7b.tool_call_reliability.contains("OpenAI-compatible"));
    }
}
