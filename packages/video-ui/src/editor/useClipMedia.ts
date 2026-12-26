/** The pictures of a timeline clip: thumbnail frames of its source range and the source's waveform peaks. */
import { useEffect, useState } from "react";
import { assetUrl } from "../lib/asset.js";
import { engineCall } from "../lib/engine.js";
import { PLAYBACK_REFRESHED, thumbnails } from "../lib/media.js";
import { errorText } from "./adapter.js";
import { decimatePeaks } from "./vendor/hyperframes/audioWaveformPeaks.js";

/** Peaks asked of `media.waveform` for a whole source. */
export const WAVEFORM_BARS = 600;

/**
 * The bars for the source range a clip uses. Peaks span the whole source file, so without its duration
 * the range cannot be placed on them and there is nothing to draw.
 */
export const hasSourceDuration = (sourceDurationS: number | undefined): sourceDurationS is number =>
  sourceDurationS !== undefined && sourceDurationS > 0;

export function clipWaveformBars(
  peaks: readonly number[] | null,
  sourceDurationS: number | undefined,
  inS: number,
  outS: number,
  bars: number,
): number[] {
  return peaks && hasSourceDuration(sourceDurationS)
    ? decimatePeaks(peaks, inS / sourceDurationS, outS / sourceDurationS, bars)
    : [];
}

/** Frame times (ms) of a clip's thumbnail strip: 10%, 40% and 70% into its source range. */
export const clipThumbTimesMs = (inS: number, outS: number) =>
  [0.1, 0.4, 0.7].map((f) => Math.round((inS + (outS - inS) * f) * 1000));

/** Asset URLs of the clip's thumbnail frames; fetched again after a grade change rebuilds the preview. */
export function useClipThumbnails(dir: string, source: string, inS: number, outS: number, width = 96): string[] {
  const [urls, setUrls] = useState<string[]>([]);
  const [graded, setGraded] = useState(0);
  useEffect(() => {
    const bump = () => setGraded((n) => n + 1);
    window.addEventListener(PLAYBACK_REFRESHED, bump);
    return () => window.removeEventListener(PLAYBACK_REFRESHED, bump);
  }, []);
  useEffect(() => {
    let cancelled = false;
    if (!(outS > inS)) return;
    thumbnails(dir, { source }, { times_ms: clipThumbTimesMs(inS, outS), width })
      .then((r) => {
        if (!cancelled) setUrls(r.frames.map((f) => assetUrl(f.path)));
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [dir, source, inS, outS, width, graded]);
  return urls;
}

/** Peaks of a whole source (`media.waveform`); `peaks` is null while loading or after a failure. */
export function useWaveformPeaks(dir: string, source: string): { peaks: number[] | null; error: string | null } {
  const [peaks, setPeaks] = useState<number[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    setPeaks(null);
    setError(null);
    engineCall<{ peaks?: number[] }>("media.waveform", { dir, source, bars: WAVEFORM_BARS })
      .then((r) => !cancelled && setPeaks(r.peaks ?? []))
      .catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [dir, source]);
  return { peaks, error };
}
