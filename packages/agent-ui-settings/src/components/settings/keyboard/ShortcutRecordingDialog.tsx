import { Button, Dialog } from "@rightkit/react-shell/react";
import { type CustomizableShortcutAction, type ShortcutActionId } from "@rightkit/agent-ui-core/lib/shortcuts/schema";
import { formatShortcutForDisplay, isRiskyBrowserShortcut, type ShortcutCombo } from "@rightkit/agent-ui-core/lib/shortcuts/bindings";
import { positional } from "@rightkit/agent-ui-core/lib/positional";
import { useShortcutRecording } from "./useShortcutRecording.js";
export { type ShortcutRecordingState, settleShortcutRecordingState, updateShortcutRecordingState } from "./shortcutRecording.js";

interface ShortcutRecordingDialogProps {
  action: CustomizableShortcutAction | null;
  overrides: Record<string, string>;
  onSave: (actionId: ShortcutActionId, combo: ShortcutCombo, replaceActionId?: ShortcutActionId) => void;
  onOpenChange: (open: boolean) => void;
}

export default function ShortcutRecordingDialog({
  action,
  overrides,
  onSave,
  onOpenChange,
  captureClassName = "mt-4 flex min-h-28 w-full items-center justify-center rounded-lg border border-line bg-panel-2 px-4 py-5 text-center outline-none focus-visible:ring-2 focus-visible:ring-accent/60",
  waitingClassName = "text-[12px] text-text-3",
}: ShortcutRecordingDialogProps & { captureClassName?: string; waitingClassName?: string }) {
  const {
    recording,
    recordingRef,
    combo,
    protectedConflict,
    prefixConflict,
    exactConflict,
    contextualPrefixConflict,
    close,
    confirm,
    handleRecordingEvent,
    clearLivePreview,
  } = useShortcutRecording({ action, overrides, onSave, onOpenChange });

  if (!action) return null;
  return (
    <Dialog
      title={`Edit shortcut: ${action.id.split("_").join(" ")}`}
      description="Press one key or a two-key sequence. The recording stays local until you confirm."
      onClose={close}
      escape={false}
      autoFocus={false}
      width={400}
    >
      <button
        type="button"
        tabIndex={0}
        ref={recordingRef}
        className={captureClassName}
        onKeyDown={(event) => handleRecordingEvent(event, "keydown")}
        onKeyUp={(event) => handleRecordingEvent(event, "keyup")}
        onBlur={clearLivePreview}
        aria-label="Shortcut recorder"
      >
        <span className="flex flex-wrap items-center justify-center gap-2">
          {positional(recording.chords).map(({ position, value: chord }) => (
            <kbd
              key={`${chord}-${position}`}
              className="rounded-md border border-line bg-bg px-3 py-2 text-[12px] font-mono text-text"
            >
              {formatShortcutForDisplay(chord)}
            </kbd>
          ))}
          {recording.livePreview ? (
            <kbd className="rounded-md border border-dashed border-line bg-bg px-3 py-2 text-[12px] font-mono text-text-3">
              {formatShortcutForDisplay(recording.livePreview)}
            </kbd>
          ) : null}
          {recording.chords.length === 0 && !recording.livePreview ? <span className={waitingClassName}>Waiting for a key…</span> : null}
        </span>
      </button>

      {recording.settled && protectedConflict ? <p className="mt-3 text-[12px] text-danger">This shortcut is reserved by {protectedConflict.action.id}.</p> : null}
      {recording.settled && prefixConflict ? <p className="mt-3 text-[12px] text-danger">This shortcut conflicts with {prefixConflict.action.id}.</p> : null}
      {recording.settled && exactConflict && !protectedConflict && !prefixConflict ? <p className="mt-3 text-[12px] text-warning">This replaces the shortcut for {exactConflict.action.id}.</p> : null}
      {recording.settled && contextualPrefixConflict && !protectedConflict && !prefixConflict ? <p className="mt-3 text-[12px] text-warning">This may overlap {contextualPrefixConflict.action.id}.</p> : null}
      {recording.settled && combo && isRiskyBrowserShortcut(combo) ? <p className="mt-3 text-[12px] text-warning">This may be intercepted by the browser or operating system.</p> : null}

      <div className="mt-4 flex justify-end gap-2">
        <Button type="button" variant="secondary" size="sm" onClick={close}>Cancel</Button>
        <Button
          type="button"
          variant="primary"
          size="sm"
          disabled={!combo || Boolean(protectedConflict) || Boolean(prefixConflict)}
          onClick={confirm}
        >
          Confirm
        </Button>
      </div>
    </Dialog>
  );
}
