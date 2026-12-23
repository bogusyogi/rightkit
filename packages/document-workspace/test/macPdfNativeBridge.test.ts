import { resetResourceCensusForTests } from "@rightkit/document-core/app/resourceCensus";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nativePdfOpen, nativePdfUpdate, resetNativePdfBridgeForTests } from "../src/documents/pdf/macPdfNativeBridge";

const { invoke, listen } = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ label: "main" }) }));

const state = {
  owner: "owner-a",
  page: 1,
  numPages: 2,
  scale: 1,
  fit: null,
  rotation: 0,
  locked: false,
  hasOutline: false,
  outline: [],
};

describe("mac PDF native bridge", () => {
  beforeEach(() => {
    listen.mockReset().mockResolvedValue(vi.fn());
    resetResourceCensusForTests();
  });
  afterEach(() => {
    resetNativePdfBridgeForTests();
    invoke.mockReset();
  });

  it("keeps queue usable after a rejected native command", async () => {
    invoke.mockRejectedValueOnce(new Error("open failed")).mockResolvedValueOnce(state);
    await expect(
      nativePdfOpen({
        owner: "owner-a",
        path: "/tmp/a.pdf",
        frame: { x: 0, y: 0, width: 10, height: 10 },
        initialView: {},
      }),
    ).rejects.toThrow("open failed");
    await expect(nativePdfUpdate({ owner: "owner-a", visible: true })).resolves.toEqual(state);
  });

  it("calls the shell command and turns its { code, message } failure into an Error", async () => {
    invoke.mockRejectedValueOnce({ code: "unsupported", message: "not available on this platform" });
    await expect(nativePdfUpdate({ owner: "owner-a", visible: true })).rejects.toMatchObject({
      message: "not available on this platform",
      code: "unsupported",
    });
    expect(invoke).toHaveBeenCalledWith("rightkit_pdf_update", { owner: "owner-a", visible: true });
  });
});
