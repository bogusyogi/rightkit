// How a dictation engine's error strings are classified, for `createErrorHumanizer`. The sentences are the host's.
import type { ErrorRule } from "./humanize-error.js";

export interface DictationErrorSentences {
  wakeWordUnavailable: string;
  noRecentTranscript: string;
  /** A poisoned runtime or settings lock. */
  internalState: string;
  clipboard: string;
}

/**
 * The rules in match order: a typed permission code is stripped, known failures take the host's sentence, and
 * errors that already explain themselves are shown as they are.
 */
export function dictationErrorRules(sentences: DictationErrorSentences): readonly ErrorRule[] {
  return [
    { pattern: /^(?:Error: )?E_PERMISSION: /, show: "strip" },
    { includes: ["wake word is not available"], show: sentences.wakeWordUnavailable },
    { includes: ["no last delivery", "no recent fill"], show: sentences.noRecentTranscript },
    { includes: ["runtime lock poisoned", "settings lock poisoned"], show: sentences.internalState },
    { includes: ["clipboard"], show: sentences.clipboard },
    { startsWith: ["transcripts:", "pro resolution:", "apple keychain:"], show: "message" },
    { includes: ["pro feature"], show: "message" },
    { includes: ["active subscription"], show: "message" },
    { includes: ["microphone", "permission", "accessibility", "keychain", "credential"], show: "message" },
    { includes: ["ffmpeg", "could not read this file", "could not run", "file not found", "unexpected format"], show: "message" },
  ];
}
