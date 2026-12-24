/** Headless project, assembly and progress behavior for host-composed workspaces. */
export * from "./app/hooks/useVideoProjects.js";
export * from "./app/hooks/useVideoAssembly.js";
export * from "./app/hooks/useProgress.js";
export type { AssembleForm, ShotInput, NarrationInput, TitleInput, TitleDraft, AssembleInput, AssembleStatus, PendingAssemble } from "./app/lib/assemble.js";

export * from "./app/hooks/useVideoWorkspace.js";
export * from "./app/lib/progressViewModel.js";
export * from "./app/hooks/useVideoHome.js";
export * from "./app/hooks/useVideoPhrases.js";
export * from "./app/hooks/useVideoRetention.js";
export * from "./app/hooks/useVideoShorts.js";
export { useVideoFramingReview, type FramingPlanView } from "./app/hooks/useVideoFramingReview.js";
export { framingStatus } from "./lib/media.js";
export * from "./app/hooks/useVideoSettings.js";
export * from "./app/hooks/useVideoRecipeLibrary.js";
export { useVideoRecipe, type VideoRecipe } from "./app/hooks/useVideoRecipe.js";
export {
  useVideoAssets,
  useVideoAssetGeneration,
  useVideoAssetPlacement,
  videoAssetIsAudio,
  videoAssetIsImage,
  videoAssetJobAction,
  videoAssetMatches,
  videoAssetPath,
  type VideoAssetFilter,
} from "./app/hooks/useVideoAssets.js";
export type { GeneratedAsset, HostJob, PlaceMode } from "./app/lib/genright.js";
export { formatUsd, unlistedChoices, type CatalogKind, type ModelRow } from "./app/lib/models.js";
export { hostDetail, type HostInfo } from "./app/lib/genright.js";

export { useVideoExports, useVideoExportThumbnail, useVideoExportPackage, type VideoExportPreset, type VideoExportJob } from "./app/hooks/useVideoExports.js";
export { useVideoBundleExport } from "./app/hooks/useVideoBundleExport.js";
export { useVideoBatchDelivery, type BatchProblem } from "./app/hooks/useVideoBatchDelivery.js";
export { useVideoPrompt, videoPromptOptions, videoPromptTitleHasSubtitle, type VideoPromptShot, type VideoPromptDuration } from "./app/hooks/useVideoPrompt.js";
export { useVideoSources, type VideoSourceIntent, type VideoSourceRow, type VideoMicState } from "./app/hooks/useVideoSources.js";
export { useVideoTimelineEditor, type VideoTimelineTab, type VideoTimelineMode, type VideoTimelinePreviewHost } from "./editor/useVideoTimelineEditor.js";
export { loadRecent, rememberProject, forgetProject } from "./app/hooks/recentProjects.js";
/** Headless clip editor behavior behind a host-drawn timeline, inspector and side panels. */
export { useColourGrade } from "./editor/useColourGrade.js";
export { useTimelineGestures, type TimelineDrag, type TimelineGestureWords } from "./editor/useTimelineGestures.js";
export { useClipThumbnails, useWaveformPeaks, clipThumbTimesMs, clipWaveformBars, hasSourceDuration, WAVEFORM_BARS } from "./editor/useClipMedia.js";
export { useTranscriptEditor } from "./editor/useTranscriptEditor.js";
export { useInspectorCommit, useTakeDraft, useDuckDraft, useTitleDraft, useNumberField, useGainSlider } from "./editor/useInspectorDrafts.js";
export { useChangeReview } from "./editor/useChangeReview.js";
export { useCaptionCorrections, useCaptionDraft } from "./editor/useCaptionCorrections.js";
