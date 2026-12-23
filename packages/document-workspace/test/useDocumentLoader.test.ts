// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type {
  FileFingerprint,
  LoadedDocument,
  ViewMeta,
  ViewMode,
} from "@rightkit/document-core/documents/types";
import { useDocumentLoader } from "../src/app/useDocumentLoader.js";
import { configureTestNotices } from "./testNotices.js";

configureTestNotices();

const PATH = "/docs/report.docx";
const word = (digest: string): LoadedDocument => ({
  path: PATH,
  displayName: "report.docx",
  format: "docx",
  content: "",
  assetUrl: digest,
  fingerprint: { mtimeMs: 1, size: 1, sourceSha256: digest },
});

const disk = { digest: "", whileRead: () => {} };

vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  readDocument: async () => {
    disk.whileRead();
    return word(disk.digest);
  },
  openFileDialog: async () => PATH,
  grantKnownFileToken: async () => null,
}));

beforeEach(() => {
  disk.digest = "on disk now";
  disk.whileRead = () => {};
});
afterEach(cleanup);

/** The loader with the Word file already open as version "opened". */
function openTab() {
  const edited = { current: false };
  const { result } = renderHook(() => {
    const [openDocs, setOpenDocs] = useState([word("opened")]);
    const [activePath, setActivePath] = useState<string | null>(null);
    const [conflict, setConflict] = useState<string | null>(null);
    const fingerprints = useRef(
      new Map<string, FileFingerprint>([[PATH, { mtimeMs: 1, size: 1, sourceSha256: "opened" }]]),
    );
    const viewsRef = useRef<Record<string, ViewMode>>({});
    const viewMetaRef = useRef<Record<string, ViewMeta>>({});
    const loader = useDocumentLoader({
      openDocs,
      setOpenDocs,
      setViews: () => {},
      viewsRef,
      viewMetaRef,
      writeEdits: () => {},
      setError: () => {},
      setConflict,
      setOpeningPath: () => {},
      setActivePath,
      fingerprints,
      refreshLibrary: async () => {},
      syncPinned: async () => {},
      isDirty: () => edited.current,
      clearImageDirty: () => {},
      withTabKey: (doc) => doc,
    });
    return { loader, openDocs, activePath, conflict, fingerprints };
  });
  return { result, edited };
}

it("opening a Word file whose tab has edits shows the tab and keeps the version they belong to", async () => {
  const { result, edited } = openTab();
  edited.current = true;
  await act(() => result.current.loader.onOpenDialog());
  expect(result.current.activePath).toBe(PATH);
  expect(result.current.openDocs[0].assetUrl).toBe("opened");
  expect(result.current.fingerprints.current.get(PATH)?.sourceSha256).toBe("opened");
});

it("opening a changed Word file again starts a new viewer on it", async () => {
  const { result } = openTab();
  await act(() => result.current.loader.onOpenDialog());
  expect(result.current.openDocs[0]).toMatchObject({ assetUrl: "on disk now", reloadSeq: 1 });
  expect(result.current.fingerprints.current.get(PATH)?.sourceSha256).toBe("on disk now");
});

it("opening an unchanged Word file again keeps its viewer", async () => {
  disk.digest = "opened";
  const { result } = openTab();
  await act(() => result.current.loader.onOpenDialog());
  expect(result.current.activePath).toBe(PATH);
  expect(result.current.openDocs[0].reloadSeq).toBeUndefined();
});

it.each([
  { digest: "on disk now", asked: PATH },
  { digest: "opened", asked: null },
])("edits made while the file is read are kept, conflict: $asked", async ({ digest, asked }) => {
  disk.digest = digest;
  const { result, edited } = openTab();
  disk.whileRead = () => {
    edited.current = true;
  };
  await act(() => result.current.loader.onOpenDialog());
  expect(result.current.conflict).toBe(asked);
  expect(result.current.openDocs[0].assetUrl).toBe("opened");
});
