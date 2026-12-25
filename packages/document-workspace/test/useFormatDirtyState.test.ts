// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FileFingerprint } from "@rightkit/document-core/documents/types";
import { docxEditCount, markDocxExport } from "@rightkit/docx-editor/documents/docx/docxExports";
import { useFormatDirtyState } from "../src/app/useFormatDirtyState.js";

const PATH = "/docs/file";

// The native save: it writes only over the version whose digest the caller names.
const disk = vi.hoisted(() => ({ digest: "opened", writes: 0 }));
vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  writeDocumentBytes: async (_path: string, _data: ArrayBuffer, expected?: string) => {
    if (expected !== undefined && expected !== disk.digest) throw { code: "write_conflict" };
    disk.writes += 1;
    disk.digest = `written-${disk.writes}`;
    return { sourceSha256: disk.digest };
  },
  parseHostError: (error: { code?: string }) => ({ code: error.code ?? "unknown" }),
}));

afterEach(cleanup);

function useHarness() {
  const fingerprints = useRef(
    new Map<string, FileFingerprint>([[PATH, { mtimeMs: 1, size: 1, sourceSha256: "opened" }]]),
  );
  const [error, setError] = useState<string | null>(null);
  const [docxDirty, setDocxDirty] = useState(new Set([PATH]));
  const [, setPdfDirty] = useState(new Set<string>());
  const [imageDirty, setImageDirty] = useState(new Set([PATH]));
  const [conflict, setConflict] = useState<string | null>(null);
  const formats = useFormatDirtyState({
    setError,
    setDocxDirty,
    setPdfDirty,
    setImageDirty,
    markSelfSaved: () => {},
    fingerprints,
    refreshFingerprint: async (path, sourceSha256) => {
      fingerprints.current.set(path, { mtimeMs: 1, size: 1, sourceSha256 });
    },
    // Same time and size as before: only the digest can tell.
    changedOnDisk: async () => false,
    setConflict,
  });
  return { formats, error, conflict, docxDirty, imageDirty };
}

describe("binary saves", () => {
  it("saves a Word document over its own last save, and never over another program's", async () => {
    disk.digest = "opened";
    const { result } = renderHook(useHarness);
    const save = async () => {
      let saved = false;
      await act(async () => {
        const buffer = new ArrayBuffer(4);
        markDocxExport(buffer, docxEditCount(PATH));
        saved = await result.current.formats.onDocxSave(PATH, buffer);
      });
      return saved;
    };
    expect(await save()).toBe(true);
    expect(await save()).toBe(true);

    act(() => result.current.formats.onDocxChange(PATH));
    disk.digest = "changed outside";
    expect(await save()).toBe(false);
    expect(disk.digest).toBe("changed outside");
    expect(result.current.conflict).toBe(PATH);
    expect(result.current.docxDirty.has(PATH)).toBe(true);
    expect(result.current.error).toBeNull();
  });

  it("keeps an image changed outside and its unsaved mark", async () => {
    disk.digest = "changed outside";
    const { result } = renderHook(useHarness);
    const payload = { buffer: new ArrayBuffer(4), extension: "png" as const, mime: "image/png" };
    await act(async () => {
      await expect(
        result.current.formats.writeImagePayload(PATH, payload, undefined, "opened"),
      ).rejects.toMatchObject({
        code: "write_conflict",
      });
    });
    expect(disk.digest).toBe("changed outside");
    expect(result.current.imageDirty.has(PATH)).toBe(true);
  });
});
