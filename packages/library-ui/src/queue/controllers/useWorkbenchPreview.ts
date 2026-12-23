import { useCallback, useEffect, useMemo } from "react";
import type { JobInfo, TranscriptDetail } from "../contract.js";
import { useFlash } from "../lib/flash.js";
import { useTranscript } from "../lib/transcriptHooks.js";
import { copyTextToClipboard } from "../lib/workbench.js";
import { countWords } from "../../reader/ReaderParts.js";

/** Transcript load, word count and copy state of a job preview. */
export function useWorkbenchPreview(args: {
  job: JobInfo | null;
  loadDetail: (id: string) => Promise<TranscriptDetail>;
  onError: (message: string) => void;
}) {
  const { job, loadDetail, onError } = args;
  const ready = job?.stage === "done";
  const { detail, loading, error } = useTranscript(job?.id, ready, loadDetail);
  const [copied, flashCopied, resetCopied] = useFlash(1400);
  // Re-arm the copy flag whenever the shown job changes. The id and stage are
  // intentional triggers that the body does not read, so they stay in the list.
  // biome-ignore lint/correctness/useExhaustiveDependencies: job identity and stage are the reset trigger
  useEffect(() => {
    resetCopied();
  }, [job?.id, job?.stage, resetCopied]);

  // Memoized so re-renders from progress events never re-scan the transcript (issue #224).
  const wordCount = useMemo(() => countWords(detail?.text), [detail?.text]);

  const copyTranscript = useCallback(() => {
    const text = detail?.text;
    if (!text) return;
    copyTextToClipboard(text)
      .then(flashCopied)
      .catch((e) => onError(String(e)));
  }, [detail, onError, flashCopied]);

  return { ready, detail, loading, error, copied, wordCount, copyTranscript };
}
