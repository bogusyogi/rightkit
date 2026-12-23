import { useState } from "react";

const COPIED_MS = 1500;
const FAILED_MS = 2000;

export function useCopyState() {
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);

  function copy(text: string) {
    navigator.clipboard
      .writeText(text)
      .then(() => {
        setCopied(true);
        setCopyFailed(false);
        setTimeout(() => setCopied(false), COPIED_MS);
      })
      .catch(() => {
        setCopyFailed(true);
        setCopied(false);
        setTimeout(() => setCopyFailed(false), FAILED_MS);
      });
  }

  return { copied, copyFailed, copy } as const;
}
