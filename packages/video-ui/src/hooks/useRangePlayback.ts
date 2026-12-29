/** Confines a media element to [startMs, endMs]: starts at the start and loops or stops at the end. */
import { useEffect, useRef } from "react";

export interface RangePlaybackMedia {
  currentTime: number;
  pause(): void;
}

export function clampRangePlayback(
  media: RangePlaybackMedia,
  timeS: number,
  { startMs, endMs, loop }: { startMs: number; endMs: number; loop?: boolean },
  { enforceEnd = true }: { enforceEnd?: boolean } = {},
): void {
  const timeMs = timeS * 1000;
  if (timeMs < startMs) {
    media.currentTime = startMs / 1000;
    return;
  }
  if (!enforceEnd || timeMs < endMs) return;
  if (loop) media.currentTime = startMs / 1000;
  else media.pause();
}

export function useRangePlayback({ startMs, endMs, loop }: { startMs: number; endMs: number; loop?: boolean }) {
  const mediaRef = useRef<HTMLMediaElement | null>(null);
  useEffect(() => {
    const media = mediaRef.current;
    if (!media) return;
    clampRangePlayback(media, media.currentTime, { startMs, endMs, loop }, { enforceEnd: endMs > startMs });
  }, [startMs, endMs, loop]);
  return {
    mediaRef,
    onReady: () => {
      if (mediaRef.current) mediaRef.current.currentTime = startMs / 1000;
    },
    onTimeChange: (timeS: number) => {
      const media = mediaRef.current;
      if (!media) return;
      clampRangePlayback(media, timeS, { startMs, endMs, loop });
    },
  };
}
