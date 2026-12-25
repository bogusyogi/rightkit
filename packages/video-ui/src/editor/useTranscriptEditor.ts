/**
 * Editing a timeline from its transcript words: loads each source's transcript, holds the word
 * selection, ripple-deletes kept words and restores cut ones through the edit session.
 */
import { useEffect, useMemo, useState } from "react";
import { errorMessage } from "../lib/engine.js";
import { transcriptShow, type Transcript } from "../lib/media.js";
import { baseName, newClipId, secondsToTicks, type ProjectShow } from "../lib/project.js";
import { insertClip, rippleDeleteRange } from "./actions.js";
import type { EditSession } from "./adapter.js";
import { supports, type CapabilityReport } from "./capabilities.js";
import {
  clipRanges,
  isWordSelected,
  restoreIndex,
  selectWord,
  selectionInfo,
  sourceToOutput,
  wordEndApproximate,
  type TimedWord,
  type WordSelection,
} from "./transcript.js";

export function useTranscriptEditor({
  show,
  session,
  caps,
  onSeek,
  onCommitted,
  onError,
  words,
}: {
  show: ProjectShow;
  session: EditSession;
  caps: CapabilityReport | null;
  /** Seek the timeline playhead (seconds). */
  onSeek: (timeS: number) => void;
  onCommitted: () => void;
  onError?: (message: string | null) => void;
  /** Revision labels. */
  words: { deleteWords: (count: number) => string; restoreWords: (count: number) => string };
}) {
  const dir = show.project.dir;
  const transcripted = useMemo(() => new Set((show.transcripts ?? []).map((t) => t.source)), [show.transcripts]);
  const ranges = useMemo(() => clipRanges(show), [show]);
  const [transcripts, setTranscripts] = useState<Record<string, Transcript>>({});
  const [loadError, setLoadError] = useState<string | null>(null);
  const [sel, setSel] = useState<WordSelection | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (transcripted.size === 0) return;
    let cancelled = false;
    (async () => {
      try {
        const ts = await Promise.all([...transcripted].map((id) => transcriptShow(dir, id)));
        if (cancelled) return;
        const next: Record<string, Transcript> = {};
        [...transcripted].forEach((id, i) => {
          next[id] = ts[i]!.transcript;
        });
        setTranscripts(next);
        setLoadError(null);
      } catch (e) {
        if (!cancelled) setLoadError(errorMessage(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [dir, transcripted]);

  const selectedTranscript = sel ? transcripts[sel.source] : undefined;
  const info = sel && selectedTranscript ? selectionInfo(selectedTranscript.words, ranges.get(sel.source) ?? [], sel) : null;
  const canDelete = supports("edit.ripple_delete", caps);

  const clickWord = (source: string, index: number, extend: boolean) => {
    setSel((prev) => selectWord(prev, source, index, extend));
    const w = transcripts[source]?.words[index];
    if (!w) return;
    const out = sourceToOutput(ranges.get(source) ?? [], w.start_ms);
    if (out != null) onSeek(out);
  };

  const run = async (apply: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await apply();
      setSel(null);
      onCommitted();
    } catch (e) {
      onError?.(errorMessage(e));
      onCommitted();
    } finally {
      setBusy(false);
    }
  };

  const deleteSelection = async () => {
    if (!info || info.spans.length === 0 || !canDelete) return;
    await run(() =>
      session.apply(
        info.spans.map((s) => rippleDeleteRange(s.startS, s.endS)),
        words.deleteWords(info.count),
      ),
    );
  };

  /** Re-inserts the cut span's source range into the footage track at the boundary where it was cut. */
  const restoreSelection = async () => {
    if (!info || !info.allCut) return;
    const track = show.timeline.video_tracks[0];
    if (!track) return;
    const inT = secondsToTicks(info.startMs / 1000);
    const outT = secondsToTicks(info.endMs / 1000);
    const index = restoreIndex(track.clips, info.source, inT, outT);
    await run(() =>
      session.apply(
        [insertClip(track.id, index, { id: newClipId(), source: info.source, source_in: inT, source_out: outT })],
        words.restoreWords(info.count),
      ),
    );
  };

  const sources = Object.entries(transcripts).map(([source, t]) => {
    const rs = ranges.get(source) ?? [];
    return {
      source,
      name: show.sources.find((s) => s.info.id === source)?.name ?? baseName(source),
      placed: rs.length > 0,
      words: (t.words as TimedWord[]).map((w, index) => ({
        ...w,
        index,
        outS: sourceToOutput(rs, w.start_ms),
        approximate: wordEndApproximate(w),
        selected: isWordSelected(sel, source, index),
      })),
    };
  });

  return {
    hasTranscripts: transcripted.size > 0,
    loading: sources.length === 0 && transcripted.size > 0 && !loadError,
    loadError,
    sources,
    selection: info ? { count: info.count, allCut: info.allCut, onTimeline: info.spans.length > 0 } : null,
    canDelete,
    busy,
    clickWord,
    deleteSelection,
    restoreSelection,
  };
}
