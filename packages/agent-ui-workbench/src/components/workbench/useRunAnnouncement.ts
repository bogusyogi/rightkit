import { useEffect, useRef, useState } from "react";

const MAX_SPOKEN_CHARS = 400;

export interface RunAnnouncementLabels {
  working: string;
  replied: string;
  truncated: string;
}

const DEFAULT_LABELS: RunAnnouncementLabels = {
  working: "Working…",
  replied: "Reply received.",
  truncated: "… more follows",
};

/**
 * The text a live region speaks for run progress. Only completed assistant turns are announced, and
 * long replies are cut short.
 */
export function useRunAnnouncement(
  messages: ReadonlyArray<{ $kind?: string; content?: string }>,
  isWorking: boolean,
  labels: RunAnnouncementLabels = DEFAULT_LABELS,
): string {
  const { working, replied, truncated } = labels;
  const [announcement, setAnnouncement] = useState("");
  const lastSpokenRef = useRef<string | null>(null);
  const wasWorkingRef = useRef(false);

  useEffect(() => {
    if (isWorking && !wasWorkingRef.current) {
      setAnnouncement(working);
    }
    wasWorkingRef.current = isWorking;
  }, [isWorking, working]);

  useEffect(() => {
    if (isWorking) return;
    const lastAssistant = [...messages]
      .reverse()
      .find((m) => m.$kind === "assistant" && (m.content ?? "").trim().length > 0);
    if (!lastAssistant) return;

    const text = (lastAssistant.content ?? "").trim();
    if (text === lastSpokenRef.current) return;
    lastSpokenRef.current = text;

    const spoken =
      text.length > MAX_SPOKEN_CHARS ? `${text.slice(0, MAX_SPOKEN_CHARS)}${truncated}` : text;
    setAnnouncement(`${replied} ${spoken}`);
  }, [messages, isWorking, replied, truncated]);

  return announcement;
}
