# Changelog

## 0.1.8

- Fixed, not compiled: on Apple Silicon every catalog model that passed the memory check read "Unknown", as the GPU reports no VRAM. The fit now takes two thirds of unified memory; `detected_vram_mb` is unchanged. (audit mailright-017-4)

## 0.1.7

- Additive (Prana LMD-1, `docs/SERVICE-HOSTING.md` rows H-1 and H-2, bogusyogi/pulse#835). `RESIDENT_HOST_RANK` (0: every host registers the intelligence resident at one rank, so none takes over; withdraws the OD1 host rank). `ResidentHostStatus` (`host`, `persistent`), with the same host values as every shared resident's status. `ResidentError` (`busy`, `deadline_exceeded`, `unavailable`): RK-D1's error set without `host_handoff`. RK-D22 and RK-D1's common request fields: `DecisionRequest.budget` (`RequestBudget`: `caller`, `work_class`, `priority`, `deadline_ms`, `cost_ceiling`, `domain`; serde default), `WorkClass` (reflex, tactical, strategic, maintenance; default tactical), `CostCeiling` (`max_compute_ms`, `max_cloud_cents`). **A struct literal of `DecisionRequest` needs `budget`** (none exists in RightKit or Pulse). No existing item changed; no backend.

## 0.1.6

- Additive (Prana LMD-4). `step` module: S for hands. `StepRequest` (goal and a closed element list), `StepAnswer` with `StepVerdict` (`Pick`, `Done`, `Stuck`, `Destructive`, `NeedsText`; no text, never types), `step_gate` (code applies `DenyList`, `StepBudget`, the enabled precondition and the calibrated bar; shadow unless the switch is on, default off), and `StepReport::compute` scoring on the correct target, preconditions and verified result, not on agreement with the cloud agent. Still no backend. Not compiled or run here.
- Additive (Prana LMD-3). `decision` module: the activation ladder gate (`gate`, `ActivationPolicy`: shadow, acts-alone tool picks behind a default-off switch, typed chains of at most four steps via `validate_plan`), `calibrated_threshold`, the split and label rules (`admit_to_split`, `LabelProvenance`; HeardRight's designated recordings enter the blind split only, C29; no cloud-chosen labels, C42), `ShadowReport::compute` on the sealed split, and `cloud_free_share` for P-41. Still no backend. Not compiled or run here.

## 0.1.5

- Additive. Needs `rightkit-models` 0.7.6. `MemoryTier::detect()`: the tier from this machine's installed memory, chosen once at start. `HeadroomTracker` (`record`, `headroom_bytes`): the 5th percentile of available-memory samples (nearest rank, at least `HEADROOM_MIN_SAMPLES` 30, at most `HEADROOM_SAMPLE_CAP` 17 280), the measured headroom `MemoryTier::admit` takes; under the minimum it is `None`, which the 8 GB tier treats as not admitted.
- `ResidencyTracker` (load on demand, unload when idle) with `LoadDecision`, `LoadKind` (`ColdStart`, `Reload`, `PressureRecovery`), `UnloadReason` (`Idle`, `MemoryPressure`) and `DEFAULT_IDLE_UNLOAD` (300 seconds, provisional). It takes time and `MemoryPressure` as inputs and loads nothing: a request on a non-resident model is deferred under any memory pressure, an unload is due under any pressure or after the idle time and never during an active use, and a load after a pressure unload is a `PressureRecovery`. `LoadKind::event` and `UnloadReason::event` give the residency journal event to record. Re-exports `MemoryPressure` and `MemorySnapshot` from `rightkit-models`.
- No existing item changed. Still no backend. Not compiled or run here.

## 0.1.4

- Additive. `MemoryTier` (`Gb8`, `Gb16Plus`), chosen from installed memory (`from_total_memory_bytes`, `from_report`; 15 GiB or more is `Gb16Plus`, unknown memory is `Gb8`). `MemoryTier::admit` is the tier rule: the 16 GB tier admits what the catalog lists; the 8 GB tier admits a resident model only if its size plus a margin fits the measured headroom (`TIER_8_MARGIN_FLOOR_BYTES` 1 GiB, or `TIER_8_MARGIN_PERCENT` 20 percent of the headroom, whichever is larger; provisional until the Air day is measured). No measured headroom means not admitted. `single_generative()` is true on the 8 GB tier.
- `DecisionRequest`, `DecisionResult`, `DecisionKind`, `DecisionMode` (default `Shadow`), `DecisionRoute`, `SlotSpan`: one typed request and answer for the decision ladder. A result carries an index into the request's closed list, slot spans, a calibrated confidence and act or escalate; it has no free text and no approval. `DecisionResult::validate` checks it against its request.
- No existing item changed. The inference seam still returns `NoLocalModelAvailable`; no backend is added. Not compiled or run here.

## 0.1.3

- Adds `LOCAL_SERVER_ENDPOINTS: [&str; 3]`, the three localhost base URLs the catalog points at (Ollama, LM Studio, llama.cpp). The catalog now reads them from the constant; the URLs are unchanged, so there is no behaviour change. A host can name the same endpoints the catalog uses instead of repeating the strings.

## 0.1.2

- Depends on rightkit-sandbox 0.7.0. `probe_hardware_with_adapter` takes the 0.7.0 `ProcessLaunchAdapter` and `ProcessLaunchContext`; hosts must depend on the same rightkit-sandbox version.

## 0.1.1

- Taken from the CodeRight app: the fit check passes the detected VRAM as `Gpu::vram_mib: Some(mb)` (was `None`), so exact-MiB fit checks apply. Behaviour change for existing callers: a model within rounding distance of the VRAM limit is now judged on exact MiB.

## 0.1.0 (unpublished)

- New crate. The agent host's local model primitives (hardware report through a sandboxed launch adapter, local model catalog and fit, provider route suggestion, bounded local inference seam) moved here from `rightkit-models` 0.5.9, where they were the `agent_local_models` module behind the `agent_local_models` feature (moved from CodeRight `coderight-local-models`). The 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/reports/family-foundation-runtime.md) found it is CodeRight code that pulled `rightkit-sandbox` and `tokio` into a foundation crate.
- Paths: `rightkit_models::agent_local_models::X` is now `rightkit_agent_local_models::X`. `FitVerdict` is still re-exported (it is `rightkit_models::FitVerdict`).
- Features: there is no `agent_local_models` feature; the whole crate is the local model layer.
- No behaviour change.
