// @vitest-environment jsdom
import { cleanup, renderHook, act } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FileFingerprint, LoadedDocument, ViewMode } from "@rightkit/document-core/documents/types";
import { initialImageEdit, setImageEditSnapshot, type ImageSaveFunction } from "@rightkit/media-ui";
import {
  docxEditCount,
  markDocxExport,
  noteDocxEdit,
} from "@rightkit/docx-editor/documents/docx/docxExports";
import type { PdfSavePlan } from "../src/documents/pdf/pdfEditModel.js";
import { readFileDraft } from "../src/app/documentDrafts.js";
import { useDocumentSaver } from "../src/app/useDocumentSaver.js";

// Node's own `localStorage` hides the page's.
vi.stubGlobal("localStorage", (globalThis as unknown as { jsdom: { window: Window } }).jsdom.window.localStorage);
import { configureTestNotices, testNotices } from "./testNotices.js";

configureTestNotices();
import {
  copyDocument,
  fileFingerprint,
  saveFileDialog,
  writeDocument,
  writeDocumentBytes,
} from "@rightkit/document-core/state/tauriBridge";

const FILE = "D:\\docs\\note.txt";

/** What the Word editor hands to a save: bytes that carry the edit count they were made at. */
function wordExport(path: string): ArrayBuffer {
  const bytes = new ArrayBuffer(4);
  markDocxExport(bytes, docxEditCount(path));
  return bytes;
}

vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  readDocument: vi.fn(async (path: string) => ({
    path,
    displayName: "note.txt",
    format: "txt" as const,
    content: "hello",
    encoding: "UTF-8",
    fingerprint: { mtimeMs: 2, size: 5 },
  })),
  writeDocument: vi.fn(async () => "UTF-8"),
  writeDocumentBytes: vi.fn(async () => ({ sourceSha256: "written" })),
  copyDocument: vi.fn(async () => {}),
  saveFileDialog: vi.fn(async () => "D:\\docs\\note-saved.txt"),
  regrantSavedTarget: vi.fn(async (target: string) => target),
  // refreshFingerprint() (called inside onSave/onSaveAs) invokes this; without it the mock returns
  // undefined and the save catch-block swallows the TypeError into a null result.
  fileFingerprint: vi.fn(async () => ({ mtimeMs: 2, size: 5 })),
  parseHostError: (error: unknown) =>
    error && typeof error === "object" && "code" in error
      ? { code: String((error as { code: unknown }).code), message: String(error) }
      : { code: "unknown", message: String(error) },
}));

vi.mock("../src/state/library.js", () => ({
  recordRecent: vi.fn(async () => {}),
}));

function useHarness() {
  const editsRef = useRef<Record<string, string>>({ [FILE]: "hello" });
  const writeEdits = vi.fn(
    (updater: (edits: Record<string, string>) => Record<string, string>) => {
      editsRef.current = updater(editsRef.current);
    },
  );
  const [, setDocxDirtyState] = useState<Set<string>>(new Set());
  const setDocxDirty = vi.fn((updater: unknown) => setDocxDirtyState(updater as never));
  const [, setPdfDirtyState] = useState<Set<string>>(new Set());
  const pdfDirtyRef = useRef<Set<string>>(new Set());
  // Mirrors useDocumentTabs.ts's real setPdfDirty: keeps the ref in sync alongside state so
  // useDocumentSaver's "was this doc already dirty before the attempt" read stays correct.
  const setPdfDirty = vi.fn((updater: unknown) => {
    setPdfDirtyState((prev) => {
      const next =
        typeof updater === "function"
          ? (updater as (p: Set<string>) => Set<string>)(prev)
          : (updater as Set<string>);
      pdfDirtyRef.current = next;
      return next;
    });
  });
  const [openDocs, setOpenDocs] = useState<LoadedDocument[]>([
    { path: FILE, displayName: "note.txt", format: "txt", content: "hello", encoding: "UTF-8" },
  ]);
  const [activePath, setActivePath] = useState<string | null>(null);
  const [views, setViews] = useState<Record<string, ViewMode>>({});
  const [error, setError] = useState<string | null>(null);
  const [conflict, setConflict] = useState<string | null>(null);
  const fingerprints = useRef<Map<string, FileFingerprint>>(new Map());
  const refreshLibrary = vi.fn(async () => {});
  const imageSaver = useRef<((output: never) => Promise<{ buffer: ArrayBuffer } | null>) | null>(
    null,
  );
  const imageSaversRef = useRef<Map<string, ImageSaveFunction>>(new Map());
  const docxSaver = useRef<(() => Promise<ArrayBuffer | null>) | null>(null);
  const docxSaversRef = useRef<Map<string, () => Promise<ArrayBuffer | null>>>(new Map());
  const pdfSaversRef = useRef<Map<string, () => Promise<Uint8Array | null>>>(new Map());
  const pdfSavePlansRef = useRef<Map<string, () => Promise<PdfSavePlan>>>(new Map());
  const clearImageDirty = vi.fn();
  const writeImagePayload = useRef(vi.fn(async (..._args: unknown[]) => true)).current;
  const releaseReplacedBackingPath = vi.fn();
  const openEdits = useRef<Set<string>>(new Set());
  const withTabKey = <T extends LoadedDocument>(doc: T, existingKey?: string): T => ({
    ...doc,
    tabKey: existingKey ?? doc.tabKey ?? "tab:1",
  });

  const saver = useDocumentSaver({
    editsRef,
    writeEdits,
    setDocxDirty,
    setPdfDirty,
    pdfDirtyRef,
    setOpenDocs,
    setActivePath,
    setViews,
    setError,
    setConflict,
    fingerprints,
    refreshLibrary,
    imageSaver,
    imageSaversRef,
    docxSaver,
    docxSaversRef,
    pdfSaversRef,
    pdfSavePlansRef,
    clearImageDirty,
    writeImagePayload,
    releaseReplacedBackingPath,
    hasOpenEdits: (path) => openEdits.current.has(path),
    withTabKey,
  });

  return {
    saver,
    openDocs,
    setOpenDocs,
    openEdits,
    writeImagePayload,
    editsRef,
    activePath,
    views,
    error,
    conflict,
    fingerprints,
    imageSaver,
    imageSaversRef,
    docxSaversRef,
    pdfSaversRef,
    pdfSavePlansRef,
    pdfDirtyRef,
  };
}

describe("useDocumentSaver", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("coalesces concurrent Save As requests for the same document", async () => {
    vi.mocked(saveFileDialog).mockClear();
    vi.mocked(writeDocument).mockClear();
    const { result } = renderHook(() => useHarness());
    const doc = result.current.openDocs[0];
    await act(async () => {
      await Promise.all([result.current.saver.onSaveAs(doc), result.current.saver.onSaveAs(doc)]);
    });
    expect(saveFileDialog).toHaveBeenCalledTimes(1);
    expect(writeDocument).toHaveBeenCalledTimes(1);
  });

  it("copies a clean PDF byte-for-byte on Save As without invoking a serializer", async () => {
    vi.mocked(copyDocument).mockClear();
    vi.mocked(writeDocumentBytes).mockClear();
    vi.mocked(saveFileDialog).mockResolvedValueOnce("D:\\docs\\report-copy.pdf");
    const { result } = renderHook(() => useHarness());
    const pdf = {
      path: "D:\\docs\\report.pdf",
      displayName: "report.pdf",
      format: "pdf" as const,
      content: "",
    };

    let saved: string | null = null;
    await act(async () => {
      saved = await result.current.saver.onSaveAs(pdf);
    });

    expect(saved).toBe("D:\\docs\\report-copy.pdf");
    expect(copyDocument).toHaveBeenCalledWith(pdf.path, "D:\\docs\\report-copy.pdf");
    expect(writeDocumentBytes).not.toHaveBeenCalled();
    expect(result.current.activePath).toBe("D:\\docs\\report-copy.pdf");
  });

  it("keeps dirty PDF edits when no serializer is registered", async () => {
    const { result } = renderHook(() => useHarness());
    const pdf = {
      path: "D:\\docs\\report.pdf",
      displayName: "report.pdf",
      format: "pdf" as const,
      content: "",
    };
    result.current.pdfDirtyRef.current = new Set([pdf.path]);

    let saved: string | null = null;
    await act(async () => {
      saved = await result.current.saver.onSave(pdf);
    });

    expect(saved).toBeNull();
    expect(result.current.pdfDirtyRef.current.has(pdf.path)).toBe(true);
    expect(result.current.error).toBe(testNotices.pdfSerializeFailed);
  });

  it("keeps newer PDF edits dirty & avoids Save As tab replacement", async () => {
    vi.mocked(saveFileDialog).mockResolvedValueOnce("D:\\docs\\report-copy.pdf");
    const { result } = renderHook(() => useHarness());
    const pdf = {
      path: "D:\\docs\\report.pdf",
      displayName: "report.pdf",
      format: "pdf" as const,
      content: "",
    };
    const commit = vi.fn(async () => ({
      committedPath: "D:\\docs\\report-copy.pdf",
      committedSha256: "saved-sha",
      affectedPages: [1],
      revision: { documentSha256: "saved-sha", pageCount: 1, pages: [] },
      preservedUnsavedEdits: true,
    }));
    result.current.pdfSavePlansRef.current.set(pdf.path, async () => ({
      commit,
      didCommit: vi.fn(async () => {}),
    }));

    let saved: string | null = null;
    await act(async () => {
      saved = await result.current.saver.onSaveAs(pdf);
    });

    expect(saved).toBeNull();
    expect(result.current.pdfDirtyRef.current.has(pdf.path)).toBe(true);
    expect(result.current.activePath).toBeNull();
    expect(result.current.openDocs.some((doc) => doc.path === "D:\\docs\\report-copy.pdf")).toBe(
      false,
    );
  });

  it.each(["save", "same-path-save-as"])(
    "suppresses watcher echo for preserved %s PDF commits",
    async (mode) => {
      vi.mocked(fileFingerprint).mockClear();
      const { result } = renderHook(() => useHarness());
      const pdf = {
        path: "D:\\docs\\report.pdf",
        displayName: "report.pdf",
        format: "pdf" as const,
        content: "",
      };
      result.current.pdfSavePlansRef.current.set(pdf.path, async () => ({
        commit: vi.fn(async () => ({
          committedPath: pdf.path,
          committedSha256: "saved-sha",
          affectedPages: [1],
          revision: { documentSha256: "saved-sha", pageCount: 1, pages: [] },
          preservedUnsavedEdits: true,
        })),
        didCommit: vi.fn(async () => {}),
      }));

      await act(async () => {
        if (mode === "same-path-save-as") {
          vi.mocked(saveFileDialog).mockResolvedValueOnce(pdf.path);
          await result.current.saver.onSaveAs(pdf);
        } else {
          await result.current.saver.onSave(pdf);
        }
      });

      expect(fileFingerprint).toHaveBeenCalledWith(pdf.path);
      expect(result.current.pdfDirtyRef.current.has(pdf.path)).toBe(true);
    },
  );

  it("keeps the file and the Word edits when Save As lands on a copy changed since it was read", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\report.docx";
    const doc = { path, displayName: "report.docx", format: "docx" as const, content: "" };
    result.current.fingerprints.current.set(path, { mtimeMs: 2, size: 5, sourceSha256: "opened" });
    result.current.docxSaversRef.current.set(path, async () => wordExport(path));
    vi.mocked(saveFileDialog).mockResolvedValueOnce(path);
    vi.mocked(writeDocumentBytes).mockRejectedValueOnce({ code: "write_conflict" });

    let saved: string | null = "unset";
    await act(async () => {
      saved = await result.current.saver.onSaveAs(doc);
    });

    expect(writeDocumentBytes).toHaveBeenLastCalledWith(path, expect.any(ArrayBuffer), "opened");
    expect(saved).toBeNull();
    expect(result.current.conflict).toBe(path);
    expect(result.current.error).toBeNull();
    expect(result.current.activePath).toBeNull();
  });

  it("checks the next image save even when the file's time could not be read after the last one", async () => {
    const { result } = renderHook(() => useHarness());
    vi.mocked(fileFingerprint).mockResolvedValueOnce(null);
    await act(() => result.current.saver.refreshFingerprint(FILE, "written"));
    expect(result.current.fingerprints.current.get(FILE)?.sourceSha256).toBe("written");
    expect(await result.current.saver.changedOnDisk(FILE)).toBe(false);
  });

  it("writes a deleted Word file anew when Save As names it again", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\gone.docx";
    const doc = { path, displayName: "gone.docx", format: "docx" as const, content: "" };
    result.current.fingerprints.current.set(path, { mtimeMs: 2, size: 5, sourceSha256: "opened" });
    result.current.docxSaversRef.current.set(path, async () => wordExport(path));
    vi.mocked(saveFileDialog).mockResolvedValueOnce(path);
    vi.mocked(fileFingerprint).mockResolvedValueOnce(null);

    await act(async () => {
      await result.current.saver.onSaveAs(doc);
    });

    expect(writeDocumentBytes).toHaveBeenLastCalledWith(path, expect.any(ArrayBuffer), undefined);
    expect(result.current.conflict).toBeNull();
  });

  it("sends the digest an image was opened with when it is saved", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\photo.png";
    const doc = { path, displayName: "photo.png", format: "image" as const, content: "" };
    result.current.fingerprints.current.set(path, { mtimeMs: 2, size: 5, sourceSha256: "opened" });
    const payload = { buffer: new ArrayBuffer(4), extension: "png" as const, mime: "image/png" };
    result.current.imageSaversRef.current.set(path, async () => payload);

    await act(async () => {
      await result.current.saver.onSave(doc);
    });

    expect(result.current.writeImagePayload).toHaveBeenCalledWith(
      path,
      payload,
      expect.any(Function),
      "opened",
    );
  });

  it("refuses Save As over a file another tab holds unsaved edits of", async () => {
    const { result } = renderHook(() => useHarness());
    const target = "D:\\docs\\other.txt";
    result.current.openEdits.current.add(target);
    vi.mocked(saveFileDialog).mockResolvedValueOnce(target);

    await act(async () => {
      await result.current.saver.onSaveAs(result.current.openDocs[0]);
    });

    expect(writeDocument).not.toHaveBeenCalled();
    expect(result.current.error).toBe(testNotices.saveTargetHasEdits("other.txt"));
    expect(result.current.openDocs.map((doc) => doc.path)).toEqual([FILE]);
  });

  it("leaves one tab when Save As names a file another tab shows", async () => {
    const { result } = renderHook(() => useHarness());
    const target = "D:\\docs\\other.txt";
    act(() =>
      result.current.setOpenDocs((docs) => [
        ...docs,
        { path: target, displayName: "other.txt", format: "txt", content: "old" },
      ]),
    );
    vi.mocked(saveFileDialog).mockResolvedValueOnce(target);

    await act(async () => {
      await result.current.saver.onSaveAs(result.current.openDocs[0]);
    });

    expect(result.current.openDocs.map((doc) => [doc.path, doc.content])).toEqual([
      [target, "hello"],
    ]);
  });

  it("keeps the tab when a Word document is edited while its copy is written", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\typed.docx";
    const doc = { path, displayName: "typed.docx", format: "docx" as const, content: "" };
    result.current.docxSaversRef.current.set(path, async () => wordExport(path));
    vi.mocked(saveFileDialog).mockResolvedValueOnce("D:\\docs\\copy.docx");
    vi.mocked(writeDocumentBytes).mockImplementationOnce(async () => {
      noteDocxEdit(path);
      return { sourceSha256: "written" };
    });

    let saved: string | null = "unset";
    await act(async () => {
      saved = await result.current.saver.onSaveAs(doc);
    });

    expect(saved).toBeNull();
    expect(result.current.activePath).toBeNull();
  });

  it("keeps the tab when a Word document is edited while the bytes it was given were made", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\given.docx";
    const doc = { path, displayName: "given.docx", format: "docx" as const, content: "" };
    const bytes = wordExport(path);
    noteDocxEdit(path);
    vi.mocked(saveFileDialog).mockResolvedValueOnce("D:\\docs\\copy.docx");

    let saved: string | null = "unset";
    await act(async () => {
      saved = await result.current.saver.onDocxSaveAs(doc, bytes);
    });

    expect(saved).toBeNull();
    expect(result.current.activePath).toBeNull();
  });

  it("moves text typed while the copy is written to the new file as unsaved", async () => {
    const { result } = renderHook(() => useHarness());
    const target = "D:\\docs\\copy.txt";
    vi.mocked(saveFileDialog).mockResolvedValueOnce(target);
    vi.mocked(writeDocument).mockImplementationOnce(async () => {
      result.current.editsRef.current = { [FILE]: "hello again" };
      return { encoding: "UTF-8" };
    });

    let saved: string | null = "unset";
    await act(async () => {
      saved = await result.current.saver.onSaveAs(result.current.openDocs[0]);
    });

    expect(saved).toBeNull();
    expect(result.current.openDocs[0]).toMatchObject({ path: target, content: "hello" });
    expect(result.current.editsRef.current[target]).toBe("hello again");
  });

  it("keeps both tabs when the other one is edited while the copy is written", async () => {
    const { result } = renderHook(() => useHarness());
    const target = "D:\\docs\\other.txt";
    act(() =>
      result.current.setOpenDocs((docs) => [
        ...docs,
        { path: target, displayName: "other.txt", format: "txt", content: "old" },
      ]),
    );
    vi.mocked(saveFileDialog).mockResolvedValueOnce(target);
    vi.mocked(writeDocument).mockImplementationOnce(async () => {
      result.current.openEdits.current.add(target);
      return { encoding: "UTF-8" };
    });

    await act(async () => {
      await result.current.saver.onSaveAs(result.current.openDocs[0]);
    });

    expect(result.current.openDocs.map((doc) => doc.path)).toEqual([FILE, target]);
    expect(result.current.error).toBe(testNotices.saveTargetHasEdits("other.txt"));
  });

  it("keeps the tab when an image is edited while its copy is written", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\photo.png";
    const doc = { path, displayName: "photo.png", format: "image" as const, content: "" };
    const edited = () =>
      setImageEditSnapshot(path, { edit: initialImageEdit(), undo: [], redo: [] });
    edited();
    result.current.openEdits.current.add(path);
    result.current.imageSaver.current = async () => ({
      buffer: new ArrayBuffer(4),
      extension: "png",
      mime: "image/png",
    });
    vi.mocked(saveFileDialog).mockResolvedValueOnce("D:\\docs\\copy.png");
    const target = "D:\\docs\\copy.png";
    const { fingerprints } = result.current;
    fingerprints.current.set(target, { mtimeMs: 1, size: 1, sourceSha256: "shown" });
    result.current.writeImagePayload.mockImplementationOnce(async () => {
      fingerprints.current.set(target, { mtimeMs: 2, size: 5, sourceSha256: "written" });
      edited();
      return true;
    });

    let saved: string | null = "unset";
    await act(async () => {
      saved = await result.current.saver.onImageSaveAs(doc);
    });

    expect(saved).toBeNull();
    expect(result.current.activePath).toBeNull();
    // A tab that shows the target still holds the old version, so its next save must ask.
    expect(fingerprints.current.get(target)?.sourceSha256).toBe("shown");
  });

  it("keeps checking a Word file whose drive was out of reach during Save As", async () => {
    const { result } = renderHook(() => useHarness());
    const path = "D:\\docs\\report.docx";
    const doc = { path, displayName: "report.docx", format: "docx" as const, content: "" };
    result.current.fingerprints.current.set(path, { mtimeMs: 2, size: 5, sourceSha256: "opened" });
    result.current.docxSaversRef.current.set(path, async () => wordExport(path));
    vi.mocked(saveFileDialog).mockResolvedValueOnce(path);
    vi.mocked(fileFingerprint).mockResolvedValueOnce(null);
    vi.mocked(writeDocumentBytes).mockRejectedValueOnce(new Error("drive not found"));

    await act(async () => {
      await result.current.saver.onSaveAs(doc);
    });

    expect(result.current.fingerprints.current.get(path)?.sourceSha256).toBe("opened");
  });

  it("keeps a recovery draft of text typed while Save As was writing", async () => {
    const { result } = renderHook(() => useHarness());
    vi.mocked(writeDocument).mockImplementationOnce(async () => {
      result.current.editsRef.current = { [FILE]: "hello world" };
      return "UTF-8";
    });
    await act(async () => {
      await result.current.saver.onSaveAs(result.current.openDocs[0]);
    });
    expect(readFileDraft("D:\\docs\\note-saved.txt")).toEqual({ base: "hello", text: "hello world" });
  });
});
