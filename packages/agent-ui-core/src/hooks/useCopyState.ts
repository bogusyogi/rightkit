import { useState } from "react";

const COPIED_MS = 1500;
const FAILED_MS = 2000;

/** Copies text and says so only once the clipboard took it; a refusal is reported as failed. */
export function useCopyState(copiedMs: number = COPIED_MS) {
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);

  function copy(text: string) {
    navigator.clipboard
      .writeText(text)
      .then(() => {
        setCopied(true);
        setCopyFailed(false);
        setTimeout(() => setCopied(false), copiedMs);
      })
      .catch(() => {
        setCopyFailed(true);
        setCopied(false);
        setTimeout(() => setCopyFailed(false), FAILED_MS);
      });
  }

  return { copied, copyFailed, copy } as const;
}
