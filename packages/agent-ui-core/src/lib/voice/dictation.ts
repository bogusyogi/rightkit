import { hostAppName, hostOption } from "../../appName.js";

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

function voiceFailureTexts(): Record<VoiceCode, string | null> {
  const name = hostOption("dictationAppName");
  const Name = name.charAt(0).toUpperCase() + name.slice(1);
  return {
    mic_unsupported: "This environment does not support microphone recording.",
    mic_denied: "Microphone access was denied.",
    mic_missing: "No microphone was found.",
    mic_busy: "The microphone is already in use.",
    mic_constraints: "This microphone does not support the requested settings.",
    mic_failed: "Could not start the microphone.",
    no_host: `${Name} is needed for dictation. Install and open ${name}, then try again.`,
    host_lost: `${Name} stopped before it finished. Try dictating again.`,
    protocol_mismatch: `This version of ${name} does not work with ${hostAppName()}. Update ${name}.`,
    host_unavailable: `${Name} is not ready yet. Try again in a moment.`,
    timeout: `${Name} took too long to answer. Try again.`,
    unsupported: `${Name} cannot transcribe this recording.`,
    input_unreadable: `${Name} could not read the recording. Try again.`,
    too_large: "The recording is too large to transcribe.",
    queue_full: `${Name} is busy. Try again in a moment.`,
    lease_unavailable: `${Name} is loading its speech model. Try again in a moment.`,
    free_limit: `Free transcription is limited to 10 minutes per file. Upgrade ${name} to Pro for unlimited length.`,
    engine_error: `${Name} could not transcribe this recording.`,
    cancelled: null,
    speech_output_unavailable: "Spoken replies are not supported in this environment.",
    read_aloud_failed: "Speech playback failed.",
  };
}

const FALLBACK_TEXT = "Dictation failed. Try again.";

/** The text for a voice failure, naming the host's apps as set now; null when nothing should show. */
export function voiceFailureText(error: unknown): string | null {
  const code =
    typeof error === "object" && error !== null && "code" in error
      ? (error as { code: unknown }).code
      : undefined;
  const texts = voiceFailureTexts();
  if (typeof code === "string" && Object.hasOwn(texts, code)) {
    return texts[code as VoiceCode];
  }
  return FALLBACK_TEXT;
}

/** The host command's own values; `needs_heard_right` is its spelling of "the dictation app is missing". */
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
