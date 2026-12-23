import { hostAppName } from "../../appName.js";
export type VoiceCode =
  | "mic_unsupported"
  | "mic_denied"
  | "mic_missing"
  | "mic_busy"
  | "mic_constraints"
  | "mic_failed"
  | "no_host"
  | "host_lost"
  | "protocol_mismatch"
  | "host_unavailable"
  | "timeout"
  | "unsupported"
  | "input_unreadable"
  | "too_large"
  | "queue_full"
  | "lease_unavailable"
  | "free_limit"
  | "engine_error"
  | "cancelled"
  | "speech_output_unavailable"
  | "read_aloud_failed";

export const HEARDRIGHT_NEEDED_TEXT =
  "HeardRight is needed for dictation. Install and open HeardRight, then try again.";

export const VOICE_FAILURE_TEXT: Record<VoiceCode, string | null> = {
  mic_unsupported: "This environment does not support microphone recording.",
  mic_denied: "Microphone access was denied.",
  mic_missing: "No microphone was found.",
  mic_busy: "The microphone is already in use.",
  mic_constraints: "This microphone does not support the requested settings.",
  mic_failed: "Could not start the microphone.",
  no_host: HEARDRIGHT_NEEDED_TEXT,
  host_lost: "HeardRight stopped before it finished. Try dictating again.",
  protocol_mismatch: `This version of HeardRight does not work with ${hostAppName()}. Update HeardRight.`,
  host_unavailable: "HeardRight is not ready yet. Try again in a moment.",
  timeout: "HeardRight took too long to answer. Try again.",
  unsupported: "HeardRight cannot transcribe this recording.",
  input_unreadable: "HeardRight could not read the recording. Try again.",
  too_large: "The recording is too large to transcribe.",
  queue_full: "HeardRight is busy. Try again in a moment.",
  lease_unavailable: "HeardRight is loading its speech model. Try again in a moment.",
  free_limit:
    "Free transcription is limited to 10 minutes per file. Upgrade HeardRight to Pro for unlimited length.",
  engine_error: "HeardRight could not transcribe this recording.",
  cancelled: null,
  speech_output_unavailable: "Spoken replies are not supported in this environment.",
  read_aloud_failed: "Speech playback failed.",
};

const FALLBACK_TEXT = "Dictation failed. Try again.";

export function voiceFailureText(error: unknown): string | null {
  const code =
    typeof error === "object" && error !== null && "code" in error
      ? (error as { code: unknown }).code
      : undefined;
  if (typeof code === "string" && code in VOICE_FAILURE_TEXT) {
    return VOICE_FAILURE_TEXT[code as VoiceCode];
  }
  return FALLBACK_TEXT;
}

export type DictationAvailability = "hidden" | "needs_heard_right" | "ready";

export interface ComposerSelection {
  start: number;
  end: number;
}

export interface DictationInsertion {
  from: number;
  to: number;
  text: string;
  caret: number;
}

export function planDictationInsertion(
  value: string,
  selection: ComposerSelection,
  spoken: string,
): DictationInsertion | null {
  const body = spoken.trim();
  if (!body) return null;
  const caret = Math.min(Math.max(selection.end, 0), value.length);
  const before = caret > 0 ? value[caret - 1] : "";
  const after = caret < value.length ? value[caret] : "";
  const lead = before && !/\s/.test(before) ? " " : "";
  const tail = after && !/\s/.test(after) ? " " : "";
  const text = `${lead}${body}${tail}`;
  return { from: caret, to: caret, text, caret: caret + lead.length + body.length };
}
