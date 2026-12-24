import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { createShortcutRegistry } from "@rightkit/react-shell";
import { moveIndex } from "@rightkit/platform-ui/headless";
import type { JobEvent, TranscriptDetail, TranscriptVariant } from "../contract.js";
import {
  countEntryMatches,
  countMatches,
  findTextForMarkdown,
  normalizeFindQuery,
  transcriptEntries,
} from "../../reader/find.js";
import { textForTab, type DetailTab } from "../../reader/text.js";
import { formatInvokeError } from "../lib/errorMessage.js";
import { useFlash } from "../lib/flash.js";
import { isTerminalStage } from "../lib/jobState.js";
import { toLibraryDetail } from "../lib/libraryDetail.js";
import { isImageRow, savedMediaKind } from "../lib/mediaSelection.js";
import type { TranscriptFileAction } from "../lib/transcriptActions.js";
import { copyTextToClipboard } from "../lib/workbench.js";

/** The engine and shell calls of the transcript reader, supplied by the host. */
export interface TranscriptDetailClient {
  /** The slim record: a text preview and the list of variants it has. */
  getTranscript: (id: string) => Promise<TranscriptDetail>;
  getVariant: (id: string, kind: string) => Promise<TranscriptVariant>;
  onJobUpdate: (listener: (event: JobEvent) => void) => Promise<() => void>;
  fileAction: (action: TranscriptFileAction, id: string) => Promise<unknown>;
  pickSavePath: (options: {
    defaultPath: string;
    filters: { name: string; extensions: string[] }[];
  }) => Promise<string | null | undefined>;
  saveTranscriptAs: (id: string, dest: string, format: DetailTab) => Promise<unknown>;
}

export interface TranscriptDetailLabels {
  /** Name of the Ctrl/Cmd+F shortcut in the shortcut registry. */
  findShortcut: string;
  /** File-type name in the save dialog. */
  saveFilterName: string;
  /** Default file name of a transcript without a title. */
  fallbackFileName: string;
}

export function isHttpUrl(value: string): boolean {
  return /^https?:\/\//i.test(value.trim());
}

/** SRT cues re-timecoded as WebVTT, for a media element's caption track. */
export function srtToVtt(srt: string): string {
  return `WEBVTT\n\n${srt.replace(/(\d{2}:\d{2}:\d{2}),(\d{3})/g, "$1.$2")}`;
}

/** The extension and the safe default file name of a saved transcript format. */
export function transcriptSaveName(
  title: string | null | undefined,
  format: DetailTab,
  fallbackName: string,
): { ext: "srt" | "md" | "txt"; fileName: string } {
  const ext = format === "srt" ? "srt" : format.startsWith("md") ? "md" : "txt";
  const fileName = `${(title ?? fallbackName).replace(/[^a-zA-Z0-9 _-]/g, "_").slice(0, 60)}.${ext}`;
  return { ext, fileName };
}

export interface TranscriptExportOption {
  format: DetailTab;
  /** Needs the paid entitlement. */
  gated: boolean;
  disabled: boolean;
}

/**
 * The export formats of a transcript in menu order. Plain text and Markdown are free; the timed
 * formats and subtitles need the entitlement and their own body. This only shapes the menu: the
 * host's backend must enforce the same gate.
 */
export function transcriptExportOptions(
  detail: TranscriptDetail,
  entitled: boolean,
): TranscriptExportOption[] {
  const gated = (format: DetailTab, body: string | null | undefined): TranscriptExportOption => ({
    format,
    gated: true,
    disabled: !body?.trim() || !entitled,
  });
  return [
    { format: "txt", gated: false, disabled: false },
    { format: "md", gated: false, disabled: false },
    gated("txtTime", detail.timed_text),
    gated("mdTime", detail.timed_md_text),
    gated("srt", detail.srt),
  ];
}

/** What a transcript record holds, and so which parts of the reader apply to it. */
export function transcriptViewState(detail: TranscriptDetail, tab: DetailTab = "txt") {
  // Image jobs (#248) are recorded as carousels, so the image check must run
  // before the carousel check; `slides` lists the saved image files.
  const isImages = isImageRow(detail);
  const isCarousel = !isImages && detail.slides.length > 0;
  const hasTranscript = Boolean(detail.text.trim());
  const mediaParts = detail.media_path?.split(/[\\/]/);
  const downloadOnly = Boolean(detail.media_path && !hasTranscript && !isCarousel);
  return {
    isImages,
    isCarousel,
    hasTranscript,
    hasTimedText: Boolean(detail.timed_text?.trim()),
    findable: hasTranscript && !isCarousel && tab !== "srt",
    hasUrl: Boolean(detail.url?.trim()),
    mediaKind: savedMediaKind(detail.media_meta, detail.media_path),
    mediaName: mediaParts?.[mediaParts.length - 1],
    downloadOnly,
    /** A saved recording that still lacks a transcript. Saved images have no sound. */
    canTranscribe: downloadOnly && !isImages,
    /** A transcript with a saved download beside it. */
    hasDownloadActions: Boolean(hasTranscript && detail.media_path),
    canCopy: Boolean(hasTranscript || detail.media_path) && !isCarousel,
    canSaveAs: hasTranscript && !isCarousel,
    /** The address opens in a browser. */
    canOpenSource: isHttpUrl(detail.url ?? ""),
    /** The file that Open and Show in folder act on. */
    fileTarget: hasTranscript ? ("transcript" as const) : detail.media_path ? ("media" as const) : null,
    canRerun: hasTranscript && Boolean(detail.url?.trim()),
  };
}

/** Whether the timed lines are on when a record loads: the reader's preference, where there are any. */
export function timestampsAtStart(detail: Pick<TranscriptDetail, "timed_text">, preferred = true): boolean {
  return preferred && Boolean(detail.timed_text?.trim());
}

/** What Copy takes: the timed text only while its lines are visible and the reader wants them copied. */
export function copyFormatFor(options: { visible: boolean; hasTimedText: boolean; keepTimestamps: boolean }): DetailTab {
  return options.visible && options.hasTimedText && options.keepTimestamps ? "txtTime" : "txt";
}

/** Load, refetch, find, playback, copy, file actions and save-as of one transcript. */
export function useTranscriptDetailController(args: {
  jobId: string;
  /** The desktop layout counts find matches over timed entries, not over the active tab's text. */
  desktop: boolean;
  client: TranscriptDetailClient;
  labels: TranscriptDetailLabels;
  /** The running transcription of this saved download; the record is refetched when it ends. */
  attachAttemptId?: string;
  /** The reader's preference for the timed lines of a record that has them. On when left out. */
  initialShowTimestamps?: boolean;
  onError?: (message: string) => void;
  onRerun?: (input: string) => void;
}) {
  const { jobId, desktop, labels, attachAttemptId, onError, onRerun } = args;
  // Primitives and a ref, so a host passing fresh objects each render neither refetches nor
  // changes the identity of the callbacks its menus depend on.
  const { findShortcut: findShortcutLabel, saveFilterName, fallbackFileName } = labels;
  const client = useRef(args.client);
  client.current = args.client;
  const preferTimestamps = useRef(args.initialShowTimestamps);
  preferTimestamps.current = args.initialShowTimestamps;

  const [detail, setDetail] = useState<TranscriptDetail | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [tab, setTab] = useState<DetailTab>("txt");
  const [copied, flashCopied] = useFlash(1500);
  const [urlCopied, flashUrlCopied] = useFlash(1500);
  const [findOpen, setFindOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [matchIndex, setMatchIndex] = useState(0);
  const [showTimestamps, setShowTimestamps] = useState(true);
  // A preference saved while the record is open applies at once; the reader's own toggle stays
  // until then.
  const loadedDetail = useRef(detail);
  loadedDetail.current = detail;
  useEffect(() => {
    if (loadedDetail.current)
      setShowTimestamps(timestampsAtStart(loadedDetail.current, args.initialShowTimestamps));
  }, [args.initialShowTimestamps]);
  // The host's player mounts on `mediaElRef`; timed lines seek it via `seekMediaTo`, and
  // `playheadS` drives the current-line highlight. `mediaBroken` is set when the WebView cannot
  // decode the file.
  const mediaElRef = useRef<HTMLMediaElement | null>(null);
  const [playheadS, setPlayheadS] = useState<number | null>(null);
  const [mediaBroken, setMediaBroken] = useState(false);
  // Fetch sequencing: a terminal-event refetch issued after the initial
  // load must not be overwritten by that older, slower response — the
  // newest request wins regardless of arrival order.
  const loadSeqRef = useRef(0);
  // Tracks whether any response has ever landed: when the newest request
  // fails and nothing usable was ever loaded, the error must surface —
  // discarding a superseded success must not leave a silent blank reader.
  const hasDetailRef = useRef(false);
  const loadDetail = useCallback(
    (options?: { showLoading?: boolean }) => {
      if (options?.showLoading) {
        setLoading(true);
        setErr(null);
        // A fresh (re)mount load — previous detail no longer counts as
        // usable data for this view.
        hasDetailRef.current = false;
      }
      const seq = ++loadSeqRef.current;
      return client.current
        .getTranscript(jobId)
        .then(async (slim) => {
          // The slim reply carries a text preview only; fetch each variant
          // the row has on its own request (each reply stays under the cap).
          const loaded: TranscriptDetail = { ...slim };
          const kinds = slim.variants ?? [];
          const fetched = await Promise.all(
            kinds.map((v) => client.current.getVariant(jobId, v.kind).catch(() => null)),
          );
          for (const v of fetched) {
            if (!v || v.text == null) continue;
            (loaded as unknown as Record<string, unknown>)[v.kind] = v.text;
          }
          return loaded;
        })
        .then((loaded) => {
          if (seq !== loadSeqRef.current) return;
          hasDetailRef.current = true;
          setDetail(loaded);
          setShowTimestamps(timestampsAtStart(loaded, preferTimestamps.current));
          setErr(null);
          setLoading(false);
        })
        .catch((e) => {
          if (seq !== loadSeqRef.current) return;
          if (options?.showLoading || !hasDetailRef.current) setErr(String(e));
          setLoading(false);
        });
    },
    [jobId],
  );

  useEffect(() => {
    setMediaBroken(false);
    setPlayheadS(null);
    void loadDetail({ showLoading: true });
  }, [loadDetail]);

  // A reader opened mid-run (or while a re-run is in flight) held a
  // pre-final snapshot — refetch when the job reaches a terminal stage so
  // the view converges on the artifacts that actually exist.
  useEffect(() => {
    const un = client.current.onJobUpdate((event) => {
      if (event.id !== jobId || !isTerminalStage(event.stage)) return;
      void loadDetail();
    });
    return () => {
      un.then((f) => f());
    };
  }, [jobId, loadDetail]);
  const lastAttempt = useRef(attachAttemptId);
  useEffect(() => {
    if (lastAttempt.current && lastAttempt.current !== attachAttemptId) void loadDetail();
    lastAttempt.current = attachAttemptId;
  }, [attachAttemptId, loadDetail]);

  // The record in the reader's shape, for the RightKit reader parts.
  const reader = useMemo(() => (detail ? toLibraryDetail(detail) : null), [detail]);
  // Find works on the deferred query so typing never blocks on re-highlighting,
  // and counts over the same text the active view renders.
  const deferredQuery = useDeferredValue(query);
  const findQuery = normalizeFindQuery(deferredQuery);
  const matchCount = useMemo(() => {
    if (!detail || !reader || !findQuery) return 0;
    if (desktop) {
      return countEntryMatches(
        transcriptEntries(reader, showTimestamps && Boolean(detail.timed_text?.trim())),
        findQuery,
      );
    }
    const text = textForTab(reader, tab);
    const isMd = tab === "md" || tab === "mdTime";
    return countMatches(isMd ? findTextForMarkdown(text) : text, findQuery);
  }, [detail, reader, desktop, findQuery, tab, showTimestamps]);
  // Reset the active match whenever the query or visible text changes so the
  // counter and scrolling stay in sync.
  // biome-ignore lint/correctness/useExhaustiveDependencies: query/tab are the intended triggers, not values read inside the effect
  useEffect(() => {
    setMatchIndex(0);
  }, [query, tab]);
  const stepMatch = useCallback(
    (delta: number) => {
      if (matchCount === 0) return;
      setMatchIndex((current) => moveIndex(current, matchCount, delta < 0 ? "prev" : "next", true));
    },
    [matchCount],
  );
  const openFind = useCallback(() => setFindOpen(true), []);
  const toggleFind =useCallback(() => setFindOpen((open) => !open), []);
  const closeFind = useCallback(() => {
    setFindOpen(false);
    setQuery("");
  }, []);
  const handleCopy = useCallback(
    (format: DetailTab = tab) => {
      if (!reader) return;
      copyTextToClipboard(textForTab(reader, format))
        .then(flashCopied)
        .catch((e) => onError?.(formatInvokeError(e)));
    },
    [reader, tab, flashCopied, onError],
  );
  const handleCopyUrl = useCallback(() => {
    if (!detail?.url) return;
    copyTextToClipboard(detail.url)
      .then(flashUrlCopied)
      .catch((e) => onError?.(formatInvokeError(e)));
  }, [detail, flashUrlCopied, onError]);
  // S-6: surface file-action failures (no such transcript, OS handler refused,
  // etc.) through the host's banner instead of swallowing them.
  const runFileAction = useCallback(
    (action: TranscriptFileAction, id: string) => {
      client.current.fileAction(action, id).catch((e) => onError?.(formatInvokeError(e)));
    },
    [onError],
  );
  const handleOpenUrl = useCallback(() => {
    if (!detail) return;
    runFileAction("openSource", detail.id);
  }, [detail, runFileAction]);
  const handleOpenFile = useCallback(() => {
    if (!detail) return;
    runFileAction("openTranscript", detail.id);
  }, [detail, runFileAction]);
  const handleOpenMedia = useCallback(() => {
    if (!detail?.media_path) return;
    runFileAction("openMedia", detail.id);
  }, [detail, runFileAction]);
  const handleReRun = useCallback(() => {
    if (!detail?.url) return;
    onRerun?.(detail.url);
  }, [detail, onRerun]);
  const handleReveal = useCallback(() => {
    if (!detail) return;
    runFileAction("revealTranscript", detail.id);
  }, [detail, runFileAction]);
  const handleRevealMedia = useCallback(() => {
    if (!detail?.media_path) return;
    runFileAction("revealMedia", detail.id);
  }, [detail, runFileAction]);

  // Timestamp click → seek. Sets only currentTime; if the element is already
  // playing it simply continues from the new position (no forced autoplay).
  const seekMediaTo = useCallback((seconds: number) => {
    const el = mediaElRef.current;
    if (!el) return;
    try {
      el.currentTime = seconds;
    } catch {
      // Element detached mid-seek — harmless.
    }
  }, []);

  /** Seek handler for timed lines; absent while nothing playable is attached. */
  const seek = detail?.media_path && !mediaBroken ? seekMediaTo : undefined;

  /** Open and Show in folder act on the transcript when there is one, else on the download. */
  const fileTarget = detail ? transcriptViewState(detail).fileTarget : null;
  const handleOpenTarget = fileTarget === "transcript" ? handleOpenFile : handleOpenMedia;
  const handleRevealTarget = fileTarget === "transcript" ? handleReveal : handleRevealMedia;

  // Quantize playhead updates to whole seconds: the active-line lookup is per
  // timed line, so sub-second state churn from timeupdate (~4/s while playing)
  // would only re-render the transcript for nothing.
  const handleMediaTime = useCallback((seconds: number) => {
    setPlayheadS((prev) =>
      prev != null && Math.floor(prev) === Math.floor(seconds) ? prev : seconds,
    );
  }, []);

  // The transcript's SRT doubles as the media element's caption track, served
  // from an in-memory blob URL.
  const captionsUrl = useMemo(() => {
    const srt = detail?.srt?.trim();
    if (!srt) return null;
    return URL.createObjectURL(new Blob([srtToVtt(srt)], { type: "text/vtt" }));
  }, [detail?.srt]);
  useEffect(
    () => () => {
      if (captionsUrl) URL.revokeObjectURL(captionsUrl);
    },
    [captionsUrl],
  );

  const handleSaveAs = useCallback(
    async (format: DetailTab = tab) => {
      if (!detail) return;
      const { ext, fileName } = transcriptSaveName(detail.title, format, fallbackFileName);
      const dest = await client.current.pickSavePath({
        defaultPath: fileName,
        filters: [{ name: saveFilterName, extensions: [ext] }],
      });
      if (!dest) return;
      client.current
        .saveTranscriptAs(detail.id, dest, format)
        .catch((e) => onError?.(formatInvokeError(e)));
    },
    [detail, onError, tab, fallbackFileName, saveFilterName],
  );

  // A different item (or a refetched detail whose media changed — e.g. a
  // download that gained a transcript) starts the player fresh; a stale
  // playhead would otherwise highlight the wrong line.
  const seenDetailId = useRef<string | null>(null);
  useEffect(() => {
    const id = detail?.id ?? null;
    if (seenDetailId.current === id) return;
    seenDetailId.current = id;
    setPlayheadS(null);
    setMediaBroken(false);
  }, [detail]);

  // Ctrl/Cmd+F opens the in-transcript find bar (only where find applies).
  useEffect(() => {
    if (!detail || detail.slides.length > 0 || tab === "srt") return;
    const registry = createShortcutRegistry();
    registry.register({
      id: "detail.find",
      chord: "ctrlormeta+f",
      label: findShortcutLabel,
      run: () => setFindOpen(true),
    });
    return registry.attach(window);
  }, [detail, tab, findShortcutLabel]);

  return {
    detail,
    reader,
    error: err,
    loading,
    tab,
    setTab,
    showTimestamps,
    setShowTimestamps,
    copied,
    urlCopied,
    findOpen,
    openFind,
    toggleFind,
    closeFind,
    query,
    setQuery,
    /** The deferred, normalised query that highlighting and match counting use. */
    findQuery,
    matchCount,
    matchIndex,
    stepMatch,
    mediaElRef,
    playheadS,
    mediaBroken,
    setMediaBroken,
    seekMediaTo,
    seek,
    handleMediaTime,
    captionsUrl,
    handleCopy,
    handleCopyUrl,
    handleOpenUrl,
    handleOpenFile,
    handleOpenMedia,
    handleReRun,
    handleReveal,
    handleRevealMedia,
    handleOpenTarget,
    handleRevealTarget,
    handleSaveAs,
  };
}
