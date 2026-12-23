// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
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

vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  readDocument: async () => word("on disk now"),
  openFileDialog: async () => PATH,
  grantKnownFileToken: async () => null,
}));

afterEach(cleanup);

it("opening a Word file whose tab has edits shows the tab and keeps the version they belong to", async () => {
  const { result } = renderHook(() => {
    const [openDocs, setOpenDocs] = useState([word("opened")]);
    const [activePath, setActivePath] = useState<string | null>(null);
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
      setConflict: () => {},
      setOpeningPath: () => {},
      setActivePath,
      fingerprints,
      refreshLibrary: async () => {},
      syncPinned: async () => {},
      isDirty: () => true,
      clearImageDirty: () => {},
      withTabKey: (doc) => doc,
    });
    return { loader, openDocs, activePath, fingerprints };
  });
  await act(() => result.current.loader.onOpenDialog());
  expect(result.current.activePath).toBe(PATH);
  expect(result.current.openDocs[0].assetUrl).toBe("opened");
  expect(result.current.fingerprints.current.get(PATH)?.sourceSha256).toBe("opened");
});
