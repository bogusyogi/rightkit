import { useState } from "react";

/** Whether to draw a remote picture: not when there is none, or this address has already failed to load. */
export function useImageFallback(url: string): { show: boolean; onError: () => void } {
  const [failed, setFailed] = useState("");
  return { show: Boolean(url) && failed !== url, onError: () => setFailed(url) };
}
