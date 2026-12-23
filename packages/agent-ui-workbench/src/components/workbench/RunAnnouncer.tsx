import { useRunAnnouncement } from "./useRunAnnouncement.js";

interface RunAnnouncerProps {
  /** Whole transcript; only completed assistant turns are announced. */
  messages: { $kind?: string; content?: string }[];
  /** True while a turn is in flight. */
  isWorking: boolean;
}

const LABELS = {
  working: "Working…",
  replied: "Assistant replied.",
  truncated: "… response continues in the transcript",
};

/**
 * Speaks run progress to assistive tech.
 *
 * The transcript renders new messages into the DOM without any live region, so
 * a screen-reader user got silence: no indication the agent had started, and no
 * announcement when the answer arrived. They had to poll the pane manually.
 *
 * Only *completed* assistant turns are announced — streaming token-by-token
 * would be an unusable firehose — and long replies are truncated, since the
 * full text remains readable in the transcript itself.
 */
export default function RunAnnouncer({ messages, isWorking }: RunAnnouncerProps) {
  const announcement = useRunAnnouncement(messages, isWorking, LABELS);

  return (
    <div aria-live="polite" aria-atomic="true" className="sr-only">
      {announcement}
    </div>
  );
}
