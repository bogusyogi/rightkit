// Pure rules of the setup flow: which step may continue, where the model step leaves to, the "Step N of M"
// count, and the chip name of a pressed key in the shortcut preview. No React, no host names: the step ids,
// labels and wording are the host's.
import type { PermissionState } from "./types.js";
import type { MicCheckState } from "./setup-recording.js";

/** "Step N of M" over the steps the user sees; empty for an id that is not listed. `format` supplies the wording. */
export function setupStepProgressLabel(
  id: string,
  stepIds: readonly string[],
  format: (position: number, total: number) => string,
): string {
  const index = stepIds.indexOf(id);
  if (index < 0) return "";
  return format(index + 1, stepIds.length);
}

/**
 * Microphone step: Continue waits for the Keychain answer (macOS), a settled microphone request and a
 * finished microphone check.
 */
export function setupHardwareReady(input: {
  permissionBusy: string | null;
  keychainState: PermissionState;
  micState: PermissionState;
  micCheckState: MicCheckState;
}): boolean {
  return (
    input.permissionBusy !== "mic" &&
    input.keychainState === "ready" &&
    !(input.micState === "ready" && input.micCheckState === "listening")
  );
}

/** Shortcuts step: macOS needs Accessibility; other platforms have nothing to grant. */
export function setupControlsReady(input: { mac: boolean; accessibilityState: PermissionState }): boolean {
  return !input.mac || input.accessibilityState === "ready";
}

/**
 * Patch that leaves the model step once its download has installed: the same state the frame's Continue saves
 * (the model step completed, current step moved to the next builtin), without the user pressing Continue.
 * `leadSteps` counts frame steps that come before the listed ones (a hidden agreement stand-in).
 */
export function setupModelAdvancePatch(
  completed: readonly string[],
  flow: { stepIds: readonly string[]; modelStepId: string; leadSteps: number },
): { completed: string[]; currentStep: number } {
  const modelIndex = flow.stepIds.indexOf(flow.modelStepId);
  return {
    completed: completed.includes(flow.modelStepId) ? [...completed] : [...completed, flow.modelStepId],
    currentStep: flow.leadSteps + modelIndex + 1,
  };
}

/**
 * The chip name of a pressed key in the shortcut preview, or null for a key that is not shown.
 * `chordNames` maps a lower-case `KeyboardEvent.key` to a chord token (`"control"` to `"ctrl"`); `format`
 * turns a token into the platform's chip names (the host's `formatChord`).
 */
export function previewChordKey(
  key: string,
  chordNames: ReadonlyMap<string, string>,
  format: (chord: string) => readonly string[],
): string | null {
  const chord = chordNames.get(key.toLowerCase());
  if (!chord) return null;
  return format(chord)[0] ?? null;
}

/** The usual `previewChordKey` map: `KeyboardEvent.key` in lower case to a chord token. */
export const PREVIEW_CHORD_NAMES: ReadonlyMap<string, string> = new Map([
  ["control", "ctrl"],
  ["shift", "shift"],
  ["alt", "alt"],
  ["meta", "win"],
  [" ", "space"],
  ["spacebar", "space"],
  ["escape", "esc"],
]);

/**
 * {@link previewChordKey} over {@link PREVIEW_CHORD_NAMES} on a platform. A hardware keyboard on iOS shows the Windows
 * chip names, not the touch ones.
 */
export function platformPreviewChordKey<P extends string>(
  key: string,
  platform: P,
  format: (chord: string, platform: P | "windows") => readonly string[],
): string | null {
  return previewChordKey(key, PREVIEW_CHORD_NAMES, (chord) => format(chord, platform === "ios" ? "windows" : platform));
}

export type SetupStatusKind = "none" | "micReady" | "audioDetected" | "other";

/**
 * What a setup status line says, so a step can hide a line its rows already show. `sentences` are the same
 * copy values the host gave the permissions and recording hooks, never a second literal.
 */
export function setupStatusKind(status: string, sentences: { micReady: string; audioDetected: string }): SetupStatusKind {
  if (!status) return "none";
  if (status === sentences.micReady) return "micReady";
  return status === sentences.audioDetected ? "audioDetected" : "other";
}

/** The one line a setup microphone row shows, in priority order; the host words each. */
export type MicCheckLine = "restricted" | "denied" | "needsAccess" | "heard" | "noSignal" | "unavailable" | "prompt";

export function micCheckView(input: { micState: PermissionState; micSignalSeen: boolean; micCheckState: MicCheckState }): {
  line: MicCheckLine;
  canRetry: boolean;
  badge: PermissionState;
} {
  const { micState, micSignalSeen, micCheckState } = input;
  const silent = micCheckState === "no_signal" || micCheckState === "unavailable";
  const line: MicCheckLine =
    micState === "restricted" ? "restricted"
    : micState === "denied" ? "denied"
    : micState !== "ready" ? "needsAccess"
    : micSignalSeen ? "heard"
    : micCheckState === "no_signal" ? "noSignal"
    : micCheckState === "unavailable" ? "unavailable"
    : "prompt";
  return { line, canRetry: micState === "ready" && silent, badge: micSignalSeen ? "ready" : micState };
}

/** Whether the microphone step repeats the shared status line, or its rows already say it. */
export function showsMicSetupStatus(kind: SetupStatusKind, micSignalSeen: boolean): boolean {
  return kind !== "none" && kind !== "micReady" && !(micSignalSeen && kind === "audioDetected");
}

/** The ids of the setup steps that grant device access: the microphone step and the shortcuts step. */
export type SetupDeviceStep = "hardware" | "controls";

/** Whether Continue is open on a setup step that grants device access. */
export function setupDeviceStepReady(
  step: SetupDeviceStep,
  input: Parameters<typeof setupHardwareReady>[0] & Parameters<typeof setupControlsReady>[0],
): boolean {
  return step === "hardware" ? setupHardwareReady(input) : setupControlsReady(input);
}
