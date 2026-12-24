/** Confines a media element to [startMs, endMs]: starts at the start and loops or stops at the end. */
import { useRef } from "react";

export function useRangePlayback({ startMs, endMs, loop }: { startMs: number; endMs: number; loop?: boolean }) {
  const mediaRef = useRef<HTMLMediaElement | null>(null);
  return {
    mediaRef,
    onReady: () => {
      if (mediaRef.current) mediaRef.current.currentTime = startMs / 1000;
    },
    onTimeChange: (timeS: number) => {
      const media = mediaRef.current;
      if (!media || timeS * 1000 < endMs) return;
      if (loop) media.currentTime = startMs / 1000;
      else media.pause();
    },
  };
}
