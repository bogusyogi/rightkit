import { type CustomizableShortcutAction, type ShortcutBindingConflict } from "@rightkit/agent-ui-core/lib/shortcuts/schema";
import { keyToShortcutToken, normalizeCombo, resolveShortcutEventKey, type ShortcutCombo } from "@rightkit/agent-ui-core/lib/shortcuts/bindings";

export const MODIFIER_KEYS = new Set(["shift", "control", "alt", "meta"]);

export const MAX_SHORTCUT_KEY_COUNT = 3;

export const SECOND_CHORD_TIMEOUT_MS = 3000;

export type RecordingKeyboardEvent = {
  altKey: boolean;
  code: string;
  ctrlKey: boolean;
  isComposing: boolean;
  key: string;
  metaKey: boolean;
  repeat: boolean;
  shiftKey: boolean;
};

export type ShortcutRecordingState = {
  chords: ShortcutCombo[];
  livePreview: ShortcutCombo | null;
  settled: boolean;
};

export function getPhysicalKeyCount(
  event: Pick<RecordingKeyboardEvent, "altKey" | "ctrlKey" | "key" | "metaKey" | "shiftKey">,
  includeEventKey = false,
): number {
  const keys = new Set<string>();
  if (event.altKey) keys.add("alt");
  if (event.ctrlKey) keys.add("control");
  if (event.metaKey) keys.add("meta");
  if (event.shiftKey) keys.add("shift");
  if (includeEventKey) keys.add(event.key.toLowerCase());
  return keys.size;
}

export function isCustomizableConflict(
  conflict: ShortcutBindingConflict,
): conflict is ShortcutBindingConflict & { action: CustomizableShortcutAction } {
  return conflict.action.customizable;
}

export function getModifierPreview(event: RecordingKeyboardEvent): ShortcutCombo | null {
  if (getPhysicalKeyCount(event) > MAX_SHORTCUT_KEY_COUNT) return null;
  const parts: string[] = [];
  if (event.metaKey || event.ctrlKey) parts.push("mod");
  if (event.shiftKey) parts.push("shift");
  if (event.altKey) parts.push("alt");
  return parts.length > 0 ? normalizeCombo(parts.join("+")) : null;
}

export function keyboardEventToCombo(event: RecordingKeyboardEvent): ShortcutCombo | null {
  if (MODIFIER_KEYS.has(event.key.toLowerCase())) return null;
  if (getPhysicalKeyCount(event, true) > MAX_SHORTCUT_KEY_COUNT) return null;
  const key = keyToShortcutToken(resolveShortcutEventKey(event));
  if (!key) return null;
  const parts: string[] = [];
  if (event.metaKey || event.ctrlKey) parts.push("mod");
  if (event.shiftKey) parts.push("shift");
  if (event.altKey) parts.push("alt");
  parts.push(key);
  return normalizeCombo(parts.join("+"));
}

export function settleShortcutRecordingState(state: ShortcutRecordingState): ShortcutRecordingState {
  return state.chords.length > 0 ? { ...state, livePreview: null, settled: true } : state;
}

export function updateShortcutRecordingState(
  state: ShortcutRecordingState,
  event: RecordingKeyboardEvent,
  phase: "keydown" | "keyup",
): ShortcutRecordingState {
  if (event.repeat || event.isComposing) return state;
  if (phase === "keyup") return { ...state, livePreview: getModifierPreview(event) };
  if (event.key === "Backspace") return { chords: state.chords.slice(0, -1), livePreview: null, settled: false };
  const chord = keyboardEventToCombo(event);
  if (chord) {
    if (state.settled) return { chords: [chord], livePreview: null, settled: false };
    const chords = state.chords.length < 2 ? [...state.chords, chord] : state.chords;
    return { chords, livePreview: null, settled: chords.length === 2 };
  }
  return { ...state, livePreview: getModifierPreview(event) };
}

/** Protected and prefix conflicts block a shortcut; the milder ones are reported only when nothing blocks. */
export function classifyShortcutConflicts(conflicts: ShortcutBindingConflict[]) {
  const customizable = conflicts.filter(isCustomizableConflict);
  const protectedConflict = conflicts.find((conflict) => !conflict.action.customizable && conflict.kind !== "contextual-prefix");
  const prefixConflict = customizable.find((conflict) => conflict.kind === "prefix");
  const blocked = Boolean(protectedConflict || prefixConflict);
  return {
    blocked,
    protectedConflict,
    prefixConflict,
    exactConflict: blocked ? undefined : customizable.find((conflict) => conflict.kind === "exact"),
    contextualPrefixConflict: blocked ? undefined : conflicts.find((conflict) => conflict.kind === "contextual-prefix"),
  };
}
