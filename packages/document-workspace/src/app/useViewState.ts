import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { saveViewState } from "../state/library.js";
import { isUntitled, type LoadedDocument, type ViewMeta, type ViewMode } from "@rightkit/document-core/documents/types";
import { resolveDocumentDrafts } from "./draftResolution.js";
import {
  flushDraft,
  flushDrafts,
  registerFileDraftDurability,
  type StampedFileDraft,
} from "./documentDrafts.js";
import type { BlockDraftRegistry } from "@rightkit/document-core/app/blockDrafts";

type StoredViewMeta = ViewMeta & {
  fileDraft?: StampedFileDraft;
  draftClearedAt?: number;
};

/** The longest a flush waits for the backend to answer. */
const FLUSH_LIMIT_MS = 1000;

/**
 * Per-format view state: preview/source mode per doc, plus the persisted visible location
 * (text/html scroll via the document pane, Markdown via its editor scroller; PDF page/zoom/fit
 * reported by the
 * viewer). Persisted per file (debounced) so reopening restores where you were. Returns the state
 * setter + refs so the document-IO flows can seed view state when a file opens/saves.
 */
export function useViewState(
  activePath: string | null,
  openDocs: LoadedDocument[],
  blockDrafts?: BlockDraftRegistry,
) {
  const [views, setViews] = useState<Record<string, ViewMode>>({});
  // Points at the active non-PDF viewer's actual scroller. Markdown owns an inner scroller so its
  // fixed editing hero never overlaps content; other formats use the document pane itself.
  const contentScrollRef = useRef<HTMLDivElement>(null);
  const viewMetaRef = useRef<Record<string, ViewMeta>>({});
  const viewsRef = useRef<Record<string, ViewMode>>({});
  const pendingSaveRef = useRef<{ path: string; timer: ReturnType<typeof setTimeout> } | null>(
    null,
  );
  // Serialize saveViewState calls per path so blocking() Rust thread-pool writes cannot commit out
  // of order (e.g. a flush persist finishing after a subsequent clear on save/discard). Snapshots
  // are captured synchronously at queue time so dropViewState deleting viewMetaRef[path] cannot
  // clobber a queued clear/scroll commit.
  const inFlightByPathRef = useRef<Map<string, Promise<void>>>(new Map());
  const queuedByPathRef = useRef<Map<string, { mode: ViewMode; meta: ViewMeta | undefined }>>(
    new Map(),
  );

  const commitViewMeta = useCallback((path: string): Promise<void> => {
    const mode = viewsRef.current[path] ?? "preview";
    const currentMeta = viewMetaRef.current[path];
    const snapshot = {
      mode,
      meta: currentMeta ? ({ ...currentMeta } as ViewMeta) : undefined,
    };

    const existing = inFlightByPathRef.current.get(path);
    if (existing) {
      queuedByPathRef.current.set(path, snapshot);
      return existing;
    }

    let chain!: Promise<void>;
    const runChain = async (initial: { mode: ViewMode; meta: ViewMeta | undefined }) => {
      let next: { mode: ViewMode; meta: ViewMeta | undefined } | undefined = initial;
      try {
        while (next) {
          try {
            await Promise.resolve(saveViewState(path, next.mode, next.meta));
          } catch {
            /* ignore */
          }
          next = queuedByPathRef.current.get(path);
          if (next) queuedByPathRef.current.delete(path);
        }
      } finally {
        // Delete synchronously before `chain` settles so a commit queued in the
        // microtask immediately after `saveViewState` resolves never sees a stale
        // in-flight entry and parks a snapshot after the loop has already exited.
        if (inFlightByPathRef.current.get(path) === chain) {
          inFlightByPathRef.current.delete(path);
        }
      }
    };

    chain = runChain(snapshot);
    inFlightByPathRef.current.set(path, chain);
    return chain;
  }, []);

  const flushViewMeta = useCallback(
    async (path?: string): Promise<void> => {
      if (path === undefined) flushDrafts();
      else flushDraft(path);
      const pending = pendingSaveRef.current;
      if (pending && (path === undefined || pending.path === path)) {
        clearTimeout(pending.timer);
        pendingSaveRef.current = null;
        void commitViewMeta(pending.path);
      }
      const targets =
        path === undefined
          ? [...inFlightByPathRef.current.values()]
          : inFlightByPathRef.current.has(path)
            ? [inFlightByPathRef.current.get(path) as Promise<void>]
            : [];
      if (targets.length > 0) {
        // The window's close waits for this: a save that never answers may not keep it open.
        let limit: ReturnType<typeof setTimeout> | undefined;
        await Promise.race([
          Promise.allSettled(targets),
          new Promise<void>((resolve) => {
            limit = setTimeout(resolve, FLUSH_LIMIT_MS);
          }),
        ]);
        clearTimeout(limit);
      }
    },
    [commitViewMeta],
  );

  const persistViewMeta = useCallback(
    (path: string) => {
      if (isUntitled(path)) return;
      const pending = pendingSaveRef.current;
      if (pending) {
        clearTimeout(pending.timer);
        pendingSaveRef.current = null;
        if (pending.path !== path) {
          // Moving to another file within the 400 ms window must not drop the first file's update.
          void commitViewMeta(pending.path);
        }
      }
      const timer = setTimeout(() => {
        if (pendingSaveRef.current?.path === path) pendingSaveRef.current = null;
        void commitViewMeta(path);
      }, 400);
      pendingSaveRef.current = { path, timer };
    },
    [commitViewMeta],
  );

  // Mirror file-backed text drafts into SQLite `view_meta` immediately so edits survive an abrupt
  // Windows WebView2 stop inside Chromium's ~5 s localStorage LevelDB flush window.
  useLayoutEffect(() => {
    return registerFileDraftDurability({
      persist: (path, draft) => {
        if (isUntitled(path)) return;
        const current = (viewMetaRef.current[path] ?? {}) as StoredViewMeta;
        const next: StoredViewMeta = { ...current, fileDraft: draft };
        delete next.draftClearedAt;
        viewMetaRef.current[path] = next;
        if (pendingSaveRef.current?.path === path) {
          clearTimeout(pendingSaveRef.current.timer);
          pendingSaveRef.current = null;
        }
        void commitViewMeta(path);
      },
      clear: (path, clearedAt) => {
        if (isUntitled(path)) return;
        const current = (viewMetaRef.current[path] ?? {}) as StoredViewMeta;
        const next: StoredViewMeta = { ...current, draftClearedAt: clearedAt };
        delete next.fileDraft;
        viewMetaRef.current[path] = next;
        if (pendingSaveRef.current?.path === path) {
          clearTimeout(pendingSaveRef.current.timer);
          pendingSaveRef.current = null;
        }
        void commitViewMeta(path);
      },
    });
  }, [commitViewMeta]);

  useEffect(() => {
    const onPageHide = () => {
      void flushViewMeta();
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") void flushViewMeta();
    };
    window.addEventListener("pagehide", onPageHide);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      void flushViewMeta();
    };
  }, [flushViewMeta]);

  // Restore the saved scroll position for the active non-PDF doc once its scroller is in the DOM.
  // Best-effort for tall async-rendered content (e.g. Markdown); PDF restores page/zoom internally.
  useEffect(() => {
    const el = contentScrollRef.current;
    if (!el || !activePath) return;
    const doc = openDocs.find((d) => d.path === activePath);
    if (!doc || doc.format === "pdf" || doc.format === "web") return;
    const target = viewMetaRef.current[activePath]?.scroll ?? 0;
    const raf = requestAnimationFrame(() => {
      el.scrollTop = target;
    });
    return () => cancelAnimationFrame(raf);
  }, [activePath, openDocs]);

  const [pendingViewChange, setPendingViewChange] = useState<{
    next: ViewMode;
    drafts: ReturnType<BlockDraftRegistry["snapshotModified"]>;
  } | null>(null);

  const applyViewFor = useCallback(
    async (path: string, next: ViewMode) => {
      setViews((v) => ({ ...v, [path]: next }));
      viewsRef.current[path] = next;
      if (pendingSaveRef.current?.path === path) {
        clearTimeout(pendingSaveRef.current.timer);
        pendingSaveRef.current = null;
      }
      if (!isUntitled(path)) await commitViewMeta(path);
    },
    [commitViewMeta],
  );

  // requestViewChange is handed to every live DocumentRouter, whose memo comparator checks it by
  // identity. Read the active path + draft registry through refs so the callback stays stable across
  // tab switches; otherwise every warm pane (up to the live cap) re-renders on each switch.
  const activePathRef = useRef(activePath);
  const blockDraftsRef = useRef(blockDrafts);
  useLayoutEffect(() => {
    activePathRef.current = activePath;
    blockDraftsRef.current = blockDrafts;
  }, [activePath, blockDrafts]);

  const requestViewChange = useCallback(
    async (next: ViewMode): Promise<void> => {
      const path = activePathRef.current;
      if (!path) return;
      const drafts = blockDraftsRef.current;
      if (drafts) {
        const modified = drafts.snapshotModified(path);
        if (modified.length > 0) {
          // Modified draft: offer Done / Discard / Stay instead of silently discarding.
          setPendingViewChange({ next, drafts: modified });
          return;
        }
        // Clean draft (not in snapshotModified but exists): close silently per contract.
        // snapshotAll returns all drafts for this document (clean only at this point, since
        // modified/stale/committing are already handled above).
        const allForDoc = drafts.snapshotAll(path);
        if (allForDoc.length > 0) {
          for (const d of allForDoc) drafts.discard(d.identity);
        }
      }
      await applyViewFor(path, next);
    },
    [applyViewFor],
  );

  const confirmViewChange = useCallback(
    async (decision: "done" | "discard" | "stay") => {
      if (!pendingViewChange || !activePath || !blockDrafts) {
        setPendingViewChange(null);
        return;
      }
      if (decision === "stay") {
        setPendingViewChange(null);
        return;
      }
      const outcome = await resolveDocumentDrafts(blockDrafts, activePath, "view-change", decision);
      if (outcome !== "resolved") {
        // failed/cancelled: keep dialog open with fresh draft snapshot so error/reason stays visible
        if (blockDrafts) {
          setPendingViewChange({
            next: pendingViewChange.next,
            drafts: blockDrafts.snapshotModified(activePath),
          });
        }
        return;
      }
      const next = pendingViewChange.next;
      setPendingViewChange(null);
      await applyViewFor(activePath, next);
    },
    [activePath, applyViewFor, blockDrafts, pendingViewChange],
  );

  const cancelViewChange = useCallback(() => setPendingViewChange(null), []);

  // Capture the non-PDF scroll position for the active doc (PDF reports its own page/zoom/fit).
  const onContentScroll = useCallback(() => {
    const el = contentScrollRef.current;
    if (!el || !activePath || isUntitled(activePath)) return;
    const doc = openDocs.find((d) => d.path === activePath);
    if (!doc || doc.format === "pdf" || doc.format === "web") return;
    viewMetaRef.current[activePath] = {
      ...(viewMetaRef.current[activePath] ?? {}),
      scroll: el.scrollTop,
    };
    persistViewMeta(activePath);
  }, [activePath, openDocs, persistViewMeta]);

  // Merge PDF view state (page/zoom/fit) reported by the viewer, and persist it.
  const onPdfViewState = useCallback(
    (m: ViewMeta) => {
      if (!activePath) return;
      viewMetaRef.current[activePath] = { ...(viewMetaRef.current[activePath] ?? {}), ...m };
      persistViewMeta(activePath);
    },
    [activePath, persistViewMeta],
  );

  // Drop a closed tab's view state (mode + scroll/page/zoom meta) from all three stores. Without
  // this, `views`/`viewsRef`/`viewMetaRef` only ever grow — every path that was ever opened stays
  // keyed in these Records for the life of the app. Exposed for useDocumentWatcher's teardownDoc to
  // call alongside its other per-close pruning (fingerprints, editsRef, etc.); this hook doesn't call
  // it itself since it has no visibility into tab close.
  const dropViewState = useCallback(
    (path: string) => {
      void flushViewMeta(path);
      setViews((v) => {
        if (!(path in v)) return v;
        const n = { ...v };
        delete n[path];
        return n;
      });
      delete viewsRef.current[path];
      delete viewMetaRef.current[path];
    },
    [flushViewMeta],
  );

  return {
    views,
    setViews,
    viewsRef,
    viewMetaRef,
    persistViewMeta,
    flushViewMeta,
    contentScrollRef,
    requestViewChange,
    confirmViewChange,
    cancelViewChange,
    pendingViewChange,
    onContentScroll,
    onPdfViewState,
    dropViewState,
  };
}
