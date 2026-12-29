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
    vi.mocked(saveViewState).mockClear();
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
});
