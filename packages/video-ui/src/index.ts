// Video editing logic over a host-supplied video engine and preview session: no screens, styles or wording.
// Install the host once (`installVideoHost`) before rendering.

// Host contract.
export {
  installVideoHost,
  videoHost,
  type VideoHost,
  type VideoEngineTransport,
  type VideoEngineStatus,
  type VideoEngineState,
  type VideoEngineHello,
  type VideoPlaybackHost,
  type PlaybackMeta,
} from "./host.js";

// Editor logic. The host draws the editor.
export { EditSession, StaleEditError, EngineEditError, type EngineCall, type EditResponse, type RevisionInfo } from "./editor/adapter.js";
export type { EditAction, UnderMode } from "./editor/actions.js";
export * as actions from "./editor/actions.js";
export * from "./editor/model.js";
export * from "./editor/capabilities.js";
export * from "./editor/keys.js";
export * from "./editor/gesture.js";
export * from "./editor/transcript.js";
export * from "./editor/colour.js";
export * from "./editor/inspector.js";
export * from "./editor/changes.js";
export * from "./editor/caption.js";
export * from "./editor/commit.js";
export * from "./lib/projectCard.js";
export * from "./lib/renderCard.js";
export * from "./lib/retention.js";
export * from "./lib/readiness.js";

// Preview.
export { useNativePlayback, useStagePlayback, useSeekRequest, tidyPlaybackError } from "./hooks/usePlayback.js";
export { useRangePlayback } from "./hooks/useRangePlayback.js";

// Typed client of the video engine, over the host.
export {
  engineCall,
  engineStatus,
  engineDoctor,
  engineBusy,
  onEngineEvent,
  revealPath,
  errorCode,
  errorMessage,
  type EngineState,
  type EngineHello,
  type EngineStatus,
  type DoctorCheck,
  type DoctorReport,
  type EngineCallError,
} from "./lib/engine.js";
export * from "./lib/media.js";
export {
  TICKS_PER_SECOND,
  secondsToTicks,
  ticksToSeconds,
  titleLabel,
  projectShow,
  appendClip,
  projectInit,
  fpsValue,
  formatSeconds,
  timecode,
  baseName,
  newClipId,
  type SourceInfo,
  type VideoClip,
  type AudioClip,
  type TitleTemplate,
  type OverlayClip,
  type Timeline as ProjectTimeline,
  type ProjectShow,
} from "./lib/project.js";
export * from "./lib/progress.js";
export { assetUrl } from "./lib/asset.js";
export { mediaSourceId, useMediaPlaybackId, isPlayable, mediaKind } from "./lib/mediaAdapters.js";

// Hooks.
export { useEngine, subscribeDoctor, getDoctor, engineHealth } from "./hooks/useEngine.js";
export { useHdrToSdr, HDR_COLOR_PRESETS, isHdrPreset, hdrPresetUnavailable } from "./hooks/useHdrToSdr.js";
export * from "./lib/presets.js";
