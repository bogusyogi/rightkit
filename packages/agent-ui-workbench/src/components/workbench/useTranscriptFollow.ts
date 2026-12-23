import { useCallback, useEffect, useRef, type RefObject } from "react";

/** Keeps a transcript pinned to its end until the reader scrolls more than 96px away. */
export function useTranscriptFollow(
  scrollRef: RefObject<HTMLElement | null>,
  changes: readonly unknown[],
) {
  const stickToBottomRef = useRef(true);
  useEffect(() => {
    const el = scrollRef.current;
    const content = el?.firstElementChild;
    if (!el || !content || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (stickToBottomRef.current) el.scrollTop = el.scrollHeight;
    });
    observer.observe(content);
    return () => observer.disconnect();
  }, [scrollRef]);
  useEffect(() => {
    const el = scrollRef.current;
    if (el && stickToBottomRef.current) el.scrollTop = el.scrollHeight;
  }, changes);
  return useCallback((el: HTMLElement) => {
    stickToBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 96;
  }, []);
}
