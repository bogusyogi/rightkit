// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  FileFingerprint,
  LoadedDocument,
  ViewMeta,
  ViewMode,
} from "@rightkit/document-core/documents/types";
import {
  clearFileDraft,
  writeFileDraftDebounced,
} from "../src/app/documentDrafts.js";
import { useDocumentLoader } from "../src/app/useDocumentLoader.js";
import { useViewState } from "../src/app/useViewState.js";
import { saveViewState } from "../src/state/library.js";
import { configureTestNotices } from "./testNotices.js";

configureTestNotices();

const NOTE_PATH = "/docs/note.txt";
const ORIGINAL = "plain note text\n";
const EDITED = "plain note text\nQA UNSAVED EDIT";

const sqliteViewMeta = new Map<string, ViewMeta>();
let diskContent = ORIGINAL;

vi.mock("../src/state/library.js", () => ({
  saveViewState: vi.fn(async (path: string, _mode: ViewMode, meta?: ViewMeta) => {
    if (meta) sqliteViewMeta.set(path, structuredClone(meta));
    else sqliteViewMeta.delete(path);
  }),
  recordRecent: vi.fn(async () => {}),
}));

vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  inTauri: () => true,
  readDocument: async (path: string): Promise<LoadedDocument> => ({
    path,
    displayName: "note.txt",
    format: "txt",
    content: diskContent,
    viewMeta: sqliteViewMeta.has(path) ? structuredClone(sqliteViewMeta.get(path)) : undefined,
    fingerprint: { mtimeMs: 1, size: diskContent.length, sourceSha256: `sha:${diskContent}` },
  }),
  openFileDialog: async () => NOTE_PATH,
  grantKnownFileToken: async () => null,
}));

function makeNoteDoc(): LoadedDocument {
  return {
    path: NOTE_PATH,
    displayName: "note.txt",
    format: "txt",
    content: diskContent,
    fingerprint: { mtimeMs: 1, size: diskContent.length, sourceSha256: `sha:${diskContent}` },
  };
}

function mountLoader() {
  return renderHook(() => {
    const [openDocs, setOpenDocs] = useState<LoadedDocument[]>([]);
    const [, setActivePath] = useState<string | null>(null);
    const [edits, setEdits] = useState<Record<string, string>>({});
    const [conflict, setConflict] = useState<string | null>(null);
    const fingerprints = useRef(new Map<string, FileFingerprint>());
    const viewsRef = useRef<Record<string, ViewMode>>({});
    const viewMetaRef = useRef<Record<string, ViewMeta>>({});
    const loader = useDocumentLoader({
      openDocs,
      setOpenDocs,
      setViews: () => {},
      viewsRef,
      viewMetaRef,
      writeEdits: (update) => setEdits((prev) => update(prev)),
      setError: () => {},
      setConflict,
      setOpeningPath: () => {},
      setActivePath,
      fingerprints,
      refreshLibrary: async () => {},
      syncPinned: async () => {},
      isDirty: () => false,
      clearImageDirty: () => {},
      withTabKey: (doc) => doc,
    });
    return { loader, edits, conflict, viewMetaRef };
  });
}

const memStorage = new Map<string, string>();
const fakeLocalStorage: Storage = {
  get length() {
    return memStorage.size;
  },
  clear() {
    memStorage.clear();
  },
  getItem(key: string) {
    return memStorage.has(key) ? (memStorage.get(key) ?? null) : null;
  },
  key(index: number) {
    return [...memStorage.keys()][index] ?? null;
  },
  removeItem(key: string) {
    memStorage.delete(key);
  },
  setItem(key: string, value: string) {
    memStorage.set(key, String(value));
  },
};

describe("file draft durability across Windows <5s hard stop (#410)", () => {
  beforeEach(() => {
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      writable: true,
      value: fakeLocalStorage,
    });
    vi.useFakeTimers();
    localStorage.clear();
    sqliteViewMeta.clear();
    diskContent = ORIGINAL;
    vi.mocked(saveViewState).mockReset();
    vi.mocked(saveViewState).mockImplementation(async (path: string, _mode: ViewMode, meta?: ViewMeta) => {
      if (meta) sqliteViewMeta.set(path, structuredClone(meta));
      else sqliteViewMeta.delete(path);
    });
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    localStorage.clear();
  });

  it("restores an unsaved file draft from SQLite view_meta when WebView2 localStorage is lost on hard stop within <5s", async () => {
    const doc = makeNoteDoc();
    const viewState = renderHook(() => useViewState(doc.path, [doc]));

    act(() => {
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    await Promise.resolve();

    // Simulate WebView2 process hard-kill inside the ~5 s Chromium LevelDB flush window:
    // localStorage loses its unflushed write, while SQLite save_view_state already committed.
    viewState.unmount();
    localStorage.clear();

    const reopened = mountLoader();
    await act(async () => {
      await reopened.result.current.loader.onOpenDialog();
    });

    expect(reopened.result.current.edits[NOTE_PATH]).toBe(EDITED);
    expect(reopened.result.current.conflict).toBeNull();
  });

  it("flushes a <400ms debounced draft into SQLite during flushViewMeta on immediate close", async () => {
    const doc = makeNoteDoc();
    const viewState = renderHook(() => useViewState(doc.path, [doc]));

    act(() => {
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(100); // still inside 400ms debounce
    });

    await act(async () => {
      await viewState.result.current.flushViewMeta();
    });
    viewState.unmount();
    localStorage.clear();

    const reopened = mountLoader();
    await act(async () => {
      await reopened.result.current.loader.onOpenDialog();
    });

    expect(reopened.result.current.edits[NOTE_PATH]).toBe(EDITED);
  });

  it("does not resurrect a discarded draft if localStorage.removeItem was not flushed before hard stop", async () => {
    const doc = makeNoteDoc();
    const viewState = renderHook(() => useViewState(doc.path, [doc]));

    act(() => {
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    const staleLocalCopy = localStorage.getItem(`vr.filedraft.${NOTE_PATH}`);
    expect(staleLocalCopy).not.toBeNull();

    act(() => {
      vi.advanceTimersByTime(50);
      clearFileDraft(NOTE_PATH);
    });
    await Promise.resolve();
    viewState.unmount();

    // Simulate Chromium LevelDB losing the removeItem while SQLite committed the clear.
    localStorage.setItem(`vr.filedraft.${NOTE_PATH}`, staleLocalCopy as string);

    const reopened = mountLoader();
    await act(async () => {
      await reopened.result.current.loader.onOpenDialog();
    });

    expect(reopened.result.current.edits[NOTE_PATH]).toBeUndefined();
    expect(localStorage.getItem(`vr.filedraft.${NOTE_PATH}`)).toBeNull();
  });

  it("still flags an on-disk conflict when a durable draft's base differs from newer disk content", async () => {
    const doc = makeNoteDoc();
    const viewState = renderHook(() => useViewState(doc.path, [doc]));

    act(() => {
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    await Promise.resolve();
    viewState.unmount();
    localStorage.clear();

    diskContent = "changed externally on disk\n";
    const reopened = mountLoader();
    await act(async () => {
      await reopened.result.current.loader.onOpenDialog();
    });

    expect(reopened.result.current.edits[NOTE_PATH]).toBe(EDITED);
    expect(reopened.result.current.conflict).toBe(NOTE_PATH);
  });

  it("preserves saved scroll and never rewrites a dead fileDraft when opening a file whose draft equals disk text", async () => {
    sqliteViewMeta.set(NOTE_PATH, {
      scroll: 420,
      fileDraft: { base: "older disk", text: ORIGINAL, updatedAt: 100 },
    } as ViewMeta);

    const mounted = renderHook(() => {
      const [openDocs, setOpenDocs] = useState<LoadedDocument[]>([]);
      const [activePath, setActivePath] = useState<string | null>(null);
      const [edits, setEdits] = useState<Record<string, string>>({});
      const [conflict, setConflict] = useState<string | null>(null);
      const fingerprints = useRef(new Map<string, FileFingerprint>());
      const viewState = useViewState(activePath, openDocs);
      const loader = useDocumentLoader({
        openDocs,
        setOpenDocs,
        setViews: viewState.setViews,
        viewsRef: viewState.viewsRef,
        viewMetaRef: viewState.viewMetaRef,
        writeEdits: (update) => setEdits((prev) => update(prev)),
        setError: () => {},
        setConflict,
        setOpeningPath: () => {},
        setActivePath,
        fingerprints,
        refreshLibrary: async () => {},
        syncPinned: async () => {},
        isDirty: () => false,
        clearImageDirty: () => {},
        withTabKey: (doc) => doc,
      });
      return { loader, viewState, edits, conflict };
    });

    await act(async () => {
      await mounted.result.current.loader.onOpenDialog();
    });

    // Simulate a subsequent scroll save after open.
    act(() => {
      mounted.result.current.viewState.viewMetaRef.current[NOTE_PATH] = {
        ...(mounted.result.current.viewState.viewMetaRef.current[NOTE_PATH] ?? {}),
        scroll: 420,
      };
      mounted.result.current.viewState.persistViewMeta(NOTE_PATH);
      vi.advanceTimersByTime(450);
    });
    await act(async () => {
      await mounted.result.current.viewState.flushViewMeta();
    });

    const stored = sqliteViewMeta.get(NOTE_PATH) as
      | (ViewMeta & { fileDraft?: unknown; draftClearedAt?: number })
      | undefined;
    expect(stored?.scroll).toBe(420);
    expect(stored?.fileDraft).toBeUndefined();
    expect(typeof stored?.draftClearedAt).toBe("number");
  });

  it("chains saveViewState per path so a slower persist never overwrites a subsequent clear, and flushViewMeta awaits the chain", async () => {
    let activeForPath = 0;
    let maxConcurrent = 0;
    const resolvers: Array<() => void> = [];
    vi.mocked(saveViewState).mockImplementation(async (path, _mode, meta) => {
      activeForPath++;
      maxConcurrent = Math.max(maxConcurrent, activeForPath);
      const snapshot = meta ? structuredClone(meta) : undefined;
      await new Promise<void>((resolve) => {
        resolvers.push(() => {
          if (snapshot) sqliteViewMeta.set(path, snapshot);
          else sqliteViewMeta.delete(path);
          activeForPath--;
          resolve();
        });
      });
    });

    const doc = makeNoteDoc();
    const viewState = renderHook(() => useViewState(doc.path, [doc]));

    // Trigger persist (call 1), then clear (call 2) before call 1 resolves.
    act(() => {
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    act(() => {
      clearFileDraft(NOTE_PATH);
    });

    // Only call 1 should be in flight; call 2 must wait until call 1 completes.
    expect(maxConcurrent).toBe(1);
    expect(resolvers).toHaveLength(1);

    let flushSettled = false;
    const flushPromise = viewState.result.current.flushViewMeta().then(() => {
      flushSettled = true;
    });

    // Resolve call 1 (persist); call 2 (clear) should now start while flushViewMeta still waits.
    await act(async () => {
      resolvers.shift()?.();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(flushSettled).toBe(false);
    expect(resolvers).toHaveLength(1);

    // Resolve call 2 (clear); flushViewMeta finishes and SQLite holds the clear, not the draft.
    await act(async () => {
      resolvers.shift()?.();
      await flushPromise;
    });
    expect(flushSettled).toBe(true);
    expect(maxConcurrent).toBe(1);

    const stored = sqliteViewMeta.get(NOTE_PATH) as
      | (ViewMeta & { fileDraft?: unknown; draftClearedAt?: number })
      | undefined;
    expect(stored?.fileDraft).toBeUndefined();
    expect(typeof stored?.draftClearedAt).toBe("number");
  });

  it("keeps scroll/page and writes draftClearedAt across both discard+close and save+close", async () => {
    // 1) Discard + close (immediate clearFileDraft then dropViewState)
    const doc = makeNoteDoc();
    const vs1 = renderHook(() => useViewState(doc.path, [doc]));
    act(() => {
      vs1.result.current.viewMetaRef.current[NOTE_PATH] = { scroll: 310 };
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    await act(async () => {
      await vs1.result.current.flushViewMeta();
    });
    act(() => {
      clearFileDraft(NOTE_PATH);
      vs1.result.current.dropViewState(NOTE_PATH);
    });
    await act(async () => {
      await vs1.result.current.flushViewMeta();
    });
    vs1.unmount();

    const afterDiscard = sqliteViewMeta.get(NOTE_PATH) as
      | (ViewMeta & { fileDraft?: unknown; draftClearedAt?: number })
      | undefined;
    expect(afterDiscard?.scroll).toBe(310);
    expect(afterDiscard?.fileDraft).toBeUndefined();
    expect(typeof afterDiscard?.draftClearedAt).toBe("number");

    // 2) Save + close while a prior persist is still in flight when dropViewState deletes viewMetaRef[path]
    sqliteViewMeta.clear();
    const resolvers: Array<() => void> = [];
    vi.mocked(saveViewState).mockImplementation(async (path, _mode, meta) => {
      const snapshot = meta ? structuredClone(meta) : undefined;
      await new Promise<void>((resolve) => {
        resolvers.push(() => {
          if (snapshot) sqliteViewMeta.set(path, snapshot);
          else sqliteViewMeta.delete(path);
          resolve();
        });
      });
    });

    const vs2 = renderHook(() => useViewState(doc.path, [doc]));
    act(() => {
      vs2.result.current.viewMetaRef.current[NOTE_PATH] = { scroll: 515, page: 3 };
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    // Prior persist is in flight; save clears the draft and closes the tab immediately.
    act(() => {
      clearFileDraft(NOTE_PATH);
      vs2.result.current.dropViewState(NOTE_PATH);
    });
    expect(vs2.result.current.viewMetaRef.current[NOTE_PATH]).toBeUndefined();

    // Drain chained saves.
    while (resolvers.length > 0) {
      await act(async () => {
        resolvers.shift()?.();
        await Promise.resolve();
        await Promise.resolve();
      });
    }
    vs2.unmount();

    const afterSaveClose = sqliteViewMeta.get(NOTE_PATH) as
      | (ViewMeta & { fileDraft?: unknown; draftClearedAt?: number })
      | undefined;
    expect(afterSaveClose?.scroll).toBe(515);
    expect(afterSaveClose?.page).toBe(3);
    expect(afterSaveClose?.fileDraft).toBeUndefined();
    expect(typeof afterSaveClose?.draftClearedAt).toBe("number");
  });

  it("does not drop a clear queued in the microtask immediately after an in-flight persist settles", async () => {
    let resolveFirst!: () => void;
    let calls = 0;
    vi.mocked(saveViewState).mockImplementation(async (path, _mode, meta) => {
      calls++;
      const snapshot = meta ? structuredClone(meta) : undefined;
      if (calls === 1) {
        await new Promise<void>((resolve) => {
          resolveFirst = () => {
            if (snapshot) sqliteViewMeta.set(path, snapshot);
            resolve();
          };
        });
        return;
      }
      if (snapshot) sqliteViewMeta.set(path, snapshot);
    });

    const doc = makeNoteDoc();
    const viewState = renderHook(() => useViewState(doc.path, [doc]));

    act(() => {
      writeFileDraftDebounced(NOTE_PATH, { base: ORIGINAL, text: EDITED });
      vi.advanceTimersByTime(450);
    });
    expect(calls).toBe(1);

    // Resolve call 1; call clearFileDraft in the microtask after runChain's loop ends and before .finally runs.
    await act(async () => {
      resolveFirst();
      await Promise.resolve();
      await Promise.resolve();
      clearFileDraft(NOTE_PATH);
      await viewState.result.current.flushViewMeta(NOTE_PATH);
    });

    expect(calls).toBe(2);
    const stored = sqliteViewMeta.get(NOTE_PATH) as
      | (ViewMeta & { fileDraft?: unknown; draftClearedAt?: number })
      | undefined;
    expect(stored?.fileDraft).toBeUndefined();
    expect(typeof stored?.draftClearedAt).toBe("number");
  });
});
