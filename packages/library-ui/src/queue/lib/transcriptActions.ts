import { formatInvokeError } from "./errorMessage.js";
import type { InvokeFn } from "./transcriptLoad.js";

export type TranscriptFileAction =
  | "openSource"
  | "openTranscript"
  | "revealTranscript"
  | "openMedia"
  | "revealMedia";

export const TRANSCRIPT_FILE_COMMANDS: Record<TranscriptFileAction, string> = {
  openSource: "open_source_url",
  openTranscript: "open_file",
  revealTranscript: "reveal_in_folder",
  openMedia: "open_media_file",
  revealMedia: "reveal_media_in_folder",
};

/** Runs one file action for a saved transcript and reports failures through `onError`. */
export function runTranscriptFileAction(
  invokeFn: InvokeFn,
  action: TranscriptFileAction,
  id: string,
  onError: (message: string) => void,
): void {
  invokeFn(TRANSCRIPT_FILE_COMMANDS[action], { id }).catch((e) => onError(formatInvokeError(e)));
}

/** A Pro action's button: an entitled reader runs it, anyone else is offered the upgrade. */
export function entitledAction(entitled: boolean, run: () => void, upgrade: (() => void) | undefined) {
  return { offersUpgrade: !entitled, onClick: entitled ? run : upgrade };
}

/** Where a transcript the plan cut short stops, in whole minutes; null for a whole one. */
export function truncatedAtMinutes(detail: { truncated_at_s?: number | null }): number | null {
  return detail.truncated_at_s == null ? null : Math.round(detail.truncated_at_s / 60);
}
