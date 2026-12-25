import { listen, type UnlistenFn } from "@rightkit/agent-ui-core/host/tauriHost";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  voiceFailureText,
  type DictationAvailability,
} from "@rightkit/agent-ui-core/lib/voice/dictation";
import { commands } from "@rightkit/agent-ui-core/host/commands";

const DEFAULT_UNAVAILABLE_TEXT =
  "Dictation is not available. Install and open the dictation app, then try again.";

export type DictationPhase = "idle" | "recording" | "transcribing" | "queued";

/** The recorder stops by itself here (`MAX_RECORDING` in `rightkit-speech-client`). */
const MAX_RECORDING_MS = 10 * 60 * 1000;

export interface DictationQueue {
  position: number;
  reason: string;
}

export type DictationQueueWhy = "dictating" | "loading" | "busy";

/** Maps the queue reason sent by the dictation app to why the queue is waiting. */
export function dictationQueueWhy(reason: string): DictationQueueWhy {
  if (reason === "dictation_active") return "dictating";
  if (reason === "loading_model") return "loading";
  return "busy";
}

export type DictationStatus =
  | { kind: "recording" }
  | { kind: "queuedNext"; why: DictationQueueWhy }
  | { kind: "queuedBehind"; ahead: number; why: DictationQueueWhy }
  | { kind: "transcribing" };

/** The one line to show: recording comes first, then the queue place, then transcribing; null when idle. */
export function dictationStatus(
  phase: DictationPhase,
  queue: DictationQueue | null,
): DictationStatus | null {
  if (phase === "recording") return { kind: "recording" };
  if (phase === "queued" && queue) {
    const why = dictationQueueWhy(queue.reason);
    return queue.position > 0
      ? { kind: "queuedBehind", ahead: queue.position, why }
      : { kind: "queuedNext", why };
  }
  return phase === "idle" ? null : { kind: "transcribing" };
}

export interface DictationOptions {
  onText: (text: string) => void;
  disabled?: boolean;
  /** Notice shown when the dictation app is missing; the host names it. */
  unavailableText?: string;
}

export interface DictationController {
  availability: DictationAvailability;
  canOpenSettings: boolean;
  openSettings: () => void;
  phase: DictationPhase;
  recording: boolean;
  /** Captured speech is still waiting or being turned into text. */
  working: boolean;
  queue: DictationQueue | null;
  /** The status line to show; see `dictationStatus`. */
  status: DictationStatus | null;
  notice: string | null;
  toggle: () => void;
  cancel: () => void;
  dismissNotice: () => void;
}

interface PhasePayload {
  phase: "transcribing" | "queued";
  position?: number;
  reason?: string;
}

async function readAvailability(): Promise<DictationAvailability> {
  try {
    const value = await commands.voice_availability();
    return value === "ready" || value === "needs_heard_right" ? value : "hidden";
  } catch {
    return "hidden";
  }
}

export function useDictation({
  onText,
  disabled = false,
  unavailableText = DEFAULT_UNAVAILABLE_TEXT,
}: DictationOptions): DictationController {
  const [availability, setAvailability] = useState<DictationAvailability>("hidden");
  const [phase, setPhase] = useState<DictationPhase>("idle");
  const [queue, setQueue] = useState<DictationQueue | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [denied, setDenied] = useState(false);
  const phaseRef = useRef<DictationPhase>("idle");
  // The start in flight, from the press until the microphone has opened or refused.
  const startingRef = useRef<{ cancelled: boolean } | null>(null);
  const onTextRef = useRef(onText);
  onTextRef.current = onText;

  const fail = useCallback((error: unknown) => {
    setNotice(voiceFailureText(error));
    setDenied(
      typeof error === "object" && error !== null && (error as { code?: unknown }).code === "mic_denied",
    );
  }, []);

  const updatePhase = useCallback((next: DictationPhase) => {
    phaseRef.current = next;
    setPhase(next);
  }, []);

  useEffect(() => {
    let live = true;
    const refresh = () => {
      void readAvailability().then((value) => {
        if (live) setAvailability(value);
      });
    };
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      live = false;
      window.removeEventListener("focus", refresh);
    };
  }, []);

  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    let live = true;
    void listen<PhasePayload>("voice-dictation-phase", (event) => {
      if (!live || phaseRef.current === "idle" || phaseRef.current === "recording") return;
      const payload = event.payload;
      if (payload.phase === "queued") {
        setQueue({ position: payload.position ?? 0, reason: payload.reason ?? "" });
        updatePhase("queued");
      } else {
        setQueue(null);
        updatePhase("transcribing");
      }
    })
      .then((stop) => {
        if (live) unlisten = stop;
        else stop();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unlisten?.();
    };
  }, [updatePhase]);

  // A cancel during a start is remembered: there is nothing to cancel until the microphone opens.
  const cancel = useCallback(() => {
    if (startingRef.current) {
      startingRef.current.cancelled = true;
      return;
    }
    if (phaseRef.current === "idle") return;
    void commands.voice_dictation_cancel().catch(() => undefined);
    if (phaseRef.current === "recording") {
      updatePhase("idle");
      setQueue(null);
    }
  }, [updatePhase]);

  const stop = useCallback(async () => {
    updatePhase("transcribing");
    try {
      const text = await commands.voice_dictation_stop();
      onTextRef.current(text);
    } catch (error) {
      fail(error);
    } finally {
      setQueue(null);
      updatePhase("idle");
    }
  }, [fail, updatePhase]);

  // Only a microphone this start opened is cancelled; after a refusal it is someone else's.
  const start = useCallback(
    async (attempt: { cancelled: boolean }) => {
      setNotice(null);
      setDenied(false);
      try {
        await commands.voice_dictation_start();
        if (attempt.cancelled) void commands.voice_dictation_cancel().catch(() => undefined);
        else updatePhase("recording");
      } catch (error) {
        if (!attempt.cancelled) fail(error);
      } finally {
        startingRef.current = null;
      }
    },
    [fail, updatePhase],
  );

  // Ask for what was heard at the limit: the screen would stay on "recording" while nothing more is recorded.
  useEffect(() => {
    if (phase !== "recording") return;
    const limit = setTimeout(() => void stop(), MAX_RECORDING_MS);
    return () => clearTimeout(limit);
  }, [phase, stop]);

  const toggle = useCallback(() => {
    if (availability === "hidden") return;
    if (phaseRef.current === "recording") {
      void stop();
      return;
    }
    if (phaseRef.current !== "idle" || startingRef.current) return;
    const attempt = { cancelled: false };
    startingRef.current = attempt;
    if (availability === "needs_heard_right") {
      void readAvailability().then((value) => {
        setAvailability(value);
        if (value === "ready" && !attempt.cancelled) {
          void start(attempt);
          return;
        }
        startingRef.current = null;
        if (!attempt.cancelled) setNotice(unavailableText);
      });
      return;
    }
    void start(attempt);
  }, [availability, start, stop, unavailableText]);

  useEffect(() => {
    if (disabled) cancel();
  }, [cancel, disabled]);
  useEffect(() => {
    const onHide = () => {
      if (document.visibilityState === "hidden") cancel();
    };
    document.addEventListener("visibilitychange", onHide);
    return () => {
      document.removeEventListener("visibilitychange", onHide);
      cancel();
    };
  }, [cancel]);

  const dismissNotice = useCallback(() => {
    setNotice(null);
    setDenied(false);
  }, []);
  const openSettings = useCallback(() => {
    void commands.voice_open_mic_settings().catch(() => undefined);
  }, []);

  return {
    availability,
    canOpenSettings: denied,
    openSettings,
    phase,
    recording: phase === "recording",
    working: phase === "transcribing" || phase === "queued",
    queue,
    status: dictationStatus(phase, queue),
    notice,
    toggle,
    cancel,
    dismissNotice,
  };
}
