import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { getShortcutBindingConflicts, shortcutActionWords, type CustomizableShortcutAction, type ShortcutActionId } from "@rightkit/agent-ui-core/lib/shortcuts/schema";
import { isRiskyBrowserShortcut, normalizeCombo, type ShortcutCombo } from "@rightkit/agent-ui-core/lib/shortcuts/bindings";
import { rightKitShortcuts } from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";
import { MODIFIER_KEYS, MAX_SHORTCUT_KEY_COUNT, SECOND_CHORD_TIMEOUT_MS, type ShortcutRecordingState, classifyShortcutConflicts, getPhysicalKeyCount, settleShortcutRecordingState, updateShortcutRecordingState } from "./shortcutRecording.js";

export interface UseShortcutRecordingOptions {
  action: CustomizableShortcutAction | null;
  overrides: Record<string, string>;
  onSave: (actionId: ShortcutActionId, combo: ShortcutCombo, replaceActionId?: ShortcutActionId) => void;
  onOpenChange: (open: boolean) => void;
}

function modifierKeyUpToCombo(event: ReactKeyboardEvent<HTMLButtonElement>): ShortcutCombo | null {
  const key = event.key.toLowerCase();
  if (!MODIFIER_KEYS.has(key)) return null;
  if (getPhysicalKeyCount(event, true) > MAX_SHORTCUT_KEY_COUNT) return null;
  const parts: string[] = [];
  if (event.metaKey || event.ctrlKey || key === "meta" || key === "control") parts.push("mod");
  if (event.shiftKey || key === "shift") parts.push("shift");
  if (event.altKey || key === "alt") parts.push("alt");
  return parts.length > 0 ? normalizeCombo(parts.join("+")) : null;
}

export function useShortcutRecording({ action, overrides, onSave, onOpenChange }: UseShortcutRecordingOptions) {
  const [recording, setRecording] = useState<ShortcutRecordingState>({ chords: [], livePreview: null, settled: false });
  const recordingRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!action) return;
    setRecording({ chords: [], livePreview: null, settled: false });
    recordingRef.current?.focus();
    rightKitShortcuts.suspend();
    return () => rightKitShortcuts.resume();
  }, [action]);

  const waitingForSecondChord = recording.chords.length === 1 && !recording.settled;
  useEffect(() => {
    if (!waitingForSecondChord) return;
    const timeout = window.setTimeout(() => setRecording(settleShortcutRecordingState), SECOND_CHORD_TIMEOUT_MS);
    return () => window.clearTimeout(timeout);
  }, [waitingForSecondChord]);

  const combo = normalizeCombo(recording.chords.join(" "));
  const { blocked, protectedConflict, prefixConflict, exactConflict, contextualPrefixConflict } = classifyShortcutConflicts(
    action && combo ? getShortcutBindingConflicts(action.id, combo, overrides) : [],
  );
  const canConfirm = Boolean(action && combo) && !blocked;
  /** Conflicts are announced once the recording has settled, not while keys are still arriving. */
  const notices = recording.settled
    ? {
        protectedConflict,
        prefixConflict,
        exactConflict,
        contextualPrefixConflict,
        risky: Boolean(combo && isRiskyBrowserShortcut(combo)),
      }
    : { protectedConflict: undefined, prefixConflict: undefined, exactConflict: undefined, contextualPrefixConflict: undefined, risky: false };

  const close = () => onOpenChange(false);
  const confirm = () => {
    if (!recording.settled) setRecording(settleShortcutRecordingState);
    if (!action || !combo || blocked) return;
    onSave(action.id, combo, exactConflict?.action.id);
    close();
  };
  const handleRecordingEvent = (event: ReactKeyboardEvent<HTMLButtonElement>, phase: "keydown" | "keyup") => {
    event.preventDefault();
    event.stopPropagation();
    const isPrefixStyleAction = Boolean(action && "prefixStyle" in action && action.prefixStyle);
    if (phase === "keyup" && isPrefixStyleAction && recording.chords.length === 0) {
      const modifierCombo = modifierKeyUpToCombo(event);
      if (modifierCombo) {
        setRecording({ chords: [modifierCombo], livePreview: null, settled: true });
        return;
      }
    }
    const nextRecording = updateShortcutRecordingState(recording, {
      altKey: event.altKey,
      code: event.nativeEvent.code,
      ctrlKey: event.ctrlKey,
      isComposing: event.nativeEvent.isComposing,
      key: event.key,
      metaKey: event.metaKey,
      repeat: event.repeat,
      shiftKey: event.shiftKey,
    }, phase);
    setRecording(isPrefixStyleAction && nextRecording.chords.length > 1 ? recording : nextRecording);
  };

  return {
    recording,
    recordingRef,
    combo,
    protectedConflict,
    prefixConflict,
    exactConflict,
    contextualPrefixConflict,
    canConfirm,
    notices,
    actionName: action ? shortcutActionWords(action.id) : "",
    waiting: recording.chords.length === 0 && !recording.livePreview,
    close,
    confirm,
    handleRecordingEvent,
    clearLivePreview: () => setRecording((current) => ({ ...current, livePreview: null })),
  };
}
