/**
 * `@rightkit/onboarding/speech`: the optional speech-setup pieces (recognition check, setup recording
 * with its microphone check and shortcut capture, microphone level meter, push-to-talk key matching).
 * Only apps with dictation use them; the generic onboarding flow stays at the package root
 * (finding F08; Adrian, 7 December 2026). The root re-exports these for one minor and drops them at
 * the next major: import them from here.
 */
export { createInvokeRecognitionCheckPort, useRecognitionCheck } from "./recognition-check.js";
export type {
  InvokeRecognitionCheckPortOptions,
  RecognitionCheckController,
  RecognitionCheckPort,
  RecognitionCheckProgress,
  RecognitionCheckResult,
  RecognitionCheckStart,
  UseRecognitionCheckOptions,
} from "./recognition-check.js";
export { micMeterFree } from "./recognition-check.js";
export { useSetupRecording } from "./setup-recording.js";
export type {
  MicCheckState,
  SetupRecordingCopy,
  SetupRecordingEvents,
  SetupRecordingPort,
  ShortcutKind,
  UseSetupRecordingArgs,
} from "./setup-recording.js";
export { clampMicLevel, micMeterActiveBars, micMeterBarHeight, useMicLevel, useMicMeter } from "./mic-meter.js";
export type { MicLevelSubscribe, MicMeterBarShape, MicMeterReading, UseMicMeterOptions } from "./mic-meter.js";
export { platformPttMatcher, resolvePttKey } from "./ptt.js";
export type { PlatformPttMatchers, ResolvePttKeyConfig } from "./ptt.js";
