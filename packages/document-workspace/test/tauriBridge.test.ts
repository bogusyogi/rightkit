// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { hostScheme } from "@rightkit/document-core/host";

const core = vi.hoisted(() => ({
  invoke: vi.fn(),
  convertFileSrc: vi.fn((path: string, protocol?: string) => `${protocol ?? "asset"}://${path}`),
}));

vi.mock("@tauri-apps/api/core", () => core);

// What the webview offers: the shell client sends every command through it.
const internals = { invoke: core.invoke };

import { readDocument, writeDocument, writeDocumentBytes } from "@rightkit/document-core/state/tauriBridge";
import { commitPdfSave } from "../src/documents/pdf/pdfBridge.js";

describe("readDocument binary stream URLs", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: internals });
  });

  it("uses the opaque stream token instead of the file path for binary asset URLs", async () => {
    core.invoke.mockResolvedValueOnce({
      path: "D:\\docs\\sample.pdf",
      content: "",
      stream_token: "stream-1",
      mtime_ms: 1,
      size: 10,
    });

    const doc = await readDocument("D:\\docs\\sample.pdf");

    expect(core.convertFileSrc).toHaveBeenCalledWith("stream-1", hostScheme("stream"));
    expect(core.convertFileSrc).not.toHaveBeenCalledWith("D:\\docs\\sample.pdf");
    expect(doc.assetUrl).toContain("stream-1?t=");
    expect(doc.assetUrl).not.toContain("sample.pdf");
  });
});

describe("writeDocument source identity", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: internals });
  });

  it("sends the source digest of a binary save in a header and answers the new one", async () => {
    core.invoke.mockResolvedValueOnce({ source_sha256: "next" });
    await expect(writeDocumentBytes("/docs/a.docx", new ArrayBuffer(2), "before")).resolves.toEqual({
      sourceSha256: "next",
    });
    const [command, , options] = core.invoke.mock.calls[0];
    expect(command).toBe("write_document_base64");
    expect(options.headers["x-rk-source-sha256"]).toBe("before");
  });

  it("forwards expected source SHA for guarded in-place saves", async () => {
    core.invoke.mockResolvedValueOnce({ encoding: "UTF-8", source_sha256: "next" });

    await expect(writeDocument("D:\\docs\\note.txt", "edited", "UTF-8", "before")).resolves.toEqual(
      {
        encoding: "UTF-8",
        sourceSha256: "next",
      },
    );
    expect(core.invoke).toHaveBeenCalledWith("write_document", {
      path: "D:\\docs\\note.txt",
      content: "edited",
      encoding: "UTF-8",
      expectedSourceSha256: "before",
    });
  });
});

describe("commitPdfSave", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: internals });
  });

  it("propagates a WriteConflict rejection (expired/replayed/mismatched token) unmodified", async () => {
    const conflict = { code: "write_conflict", message: "target changed before save" };
    core.invoke.mockRejectedValueOnce(conflict);
    await expect(commitPdfSave("stale-token")).rejects.toEqual(conflict);
  });
});
