// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { useViewState } from "../src/app/useViewState.js";
import { saveViewState } from "../src/state/library.js";

vi.mock("../src/state/library.js", () => ({
  saveViewState: vi.fn(async () => {}),
}));

const DOC_A: LoadedDocument = {
  path: "/docs/a.pdf",
  displayName: "a.pdf",
  format: "pdf",
  content: "",
  encoding: "UTF-8",
};

const DOC_B: LoadedDocument = {
  path: "/docs/b.pdf",
  displayName: "b.pdf",
  format: "pdf",
  content: "",
  encoding: "UTF-8",
};

describe("useViewState flush and multi-document persistence", () => {
  const saveMock = vi.mocked(saveViewState);

  beforeEach(() => {
    vi.useFakeTimers();
    saveMock.mockReset();
    saveMock.mockResolvedValue(undefined);
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("flushes a pending save on immediate unmount before the 400 ms debounce expires", () => {
    const { result, unmount } = renderHook(() => useViewState(DOC_A.path, [DOC_A]));

    act(() => {
      result.current.onPdfViewState({ page: 7, scale: 1.5, fit: "width", rotation: 0 });
    });
    expect(saveMock).not.toHaveBeenCalled();

    unmount();

    expect(saveMock).toHaveBeenCalledTimes(1);
    expect(saveMock).toHaveBeenCalledWith(
      DOC_A.path,
      "preview",
      expect.objectContaining({ page: 7, scale: 1.5 }),
    );
  });

  it("flushes a pending save on pagehide and does not double-save after 400 ms", () => {
    const { result } = renderHook(() => useViewState(DOC_A.path, [DOC_A]));

    act(() => {
      result.current.onPdfViewState({ page: 7, scale: 1, fit: "width", rotation: 0 });
    });
    expect(saveMock).not.toHaveBeenCalled();

    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });

    expect(saveMock).toHaveBeenCalledTimes(1);
    expect(saveMock).toHaveBeenCalledWith(
      DOC_A.path,
      "preview",
      expect.objectContaining({ page: 7 }),
    );

    act(() => {
      vi.advanceTimersByTime(500);
    });
    expect(saveMock).toHaveBeenCalledTimes(1);
  });

  it("flushes a pending save when visibilitychange transitions to hidden", () => {
    const { result } = renderHook(() => useViewState(DOC_A.path, [DOC_A]));

    act(() => {
      result.current.onPdfViewState({ page: 4, scale: 1, fit: "width", rotation: 0 });
    });

    const descriptor = Object.getOwnPropertyDescriptor(document, "visibilityState");
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    try {
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
    } finally {
      if (descriptor) Object.defineProperty(document, "visibilityState", descriptor);
      else delete (document as unknown as Record<string, unknown>).visibilityState;
    }

    expect(saveMock).toHaveBeenCalledTimes(1);
    expect(saveMock).toHaveBeenCalledWith(
      DOC_A.path,
      "preview",
      expect.objectContaining({ page: 4 }),
    );
  });

  it("saves both file A and file B when both persist within 400 ms", () => {
    const { result, rerender } = renderHook(
      ({ active }: { active: string | null }) => useViewState(active, [DOC_A, DOC_B]),
      { initialProps: { active: DOC_A.path } },
    );

    act(() => {
      result.current.onPdfViewState({ page: 7, scale: 1, fit: "width", rotation: 0 });
    });
    expect(saveMock).not.toHaveBeenCalled();

    rerender({ active: DOC_B.path });
    act(() => {
      vi.advanceTimersByTime(100);
      result.current.onPdfViewState({ page: 3, scale: 1, fit: "width", rotation: 0 });
    });

    // Switching to B flushes A immediately instead of cancelling A's pending save.
    expect(saveMock).toHaveBeenCalledTimes(1);
    expect(saveMock).toHaveBeenCalledWith(
      DOC_A.path,
      "preview",
      expect.objectContaining({ page: 7 }),
    );

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(saveMock).toHaveBeenCalledTimes(2);
    expect(saveMock).toHaveBeenNthCalledWith(
      2,
      DOC_B.path,
      "preview",
      expect.objectContaining({ page: 3 }),
    );
  });

  it("awaits the in-flight saveViewState promise in flushViewMeta for close/quit callers", async () => {
    let resolveSave!: () => void;
    saveMock.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveSave = resolve;
        }),
    );

    const { result } = renderHook(() => useViewState(DOC_A.path, [DOC_A]));

    act(() => {
      result.current.onPdfViewState({ page: 9, scale: 1, fit: "width", rotation: 0 });
    });

    let settled = false;
    const flushPromise = result.current.flushViewMeta().then(() => {
      settled = true;
    });

    await Promise.resolve();
    expect(saveMock).toHaveBeenCalledTimes(1);
    expect(settled).toBe(false);

    resolveSave();
    await flushPromise;
    expect(settled).toBe(true);
  });

  it("stops waiting for a save that never answers, so the window can close", async () => {
    saveMock.mockReturnValue(new Promise<void>(() => {}));
    const { result } = renderHook(() => useViewState(DOC_A.path, [DOC_A]));
    act(() => {
      result.current.onPdfViewState({ page: 7, scale: 1, fit: "width", rotation: 0 });
    });
    let settled = false;
    const flushed = result.current.flushViewMeta().then(() => {
      settled = true;
    });
    await vi.advanceTimersByTimeAsync(999);
    expect(settled).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    await flushed;
    expect(settled).toBe(true);
  });

  it("flushes pending view state before dropViewState clears the closed tab refs", () => {
    const { result } = renderHook(() => useViewState(DOC_A.path, [DOC_A]));

    act(() => {
      result.current.onPdfViewState({ page: 6, scale: 1, fit: "width", rotation: 0 });
      result.current.dropViewState(DOC_A.path);
    });

    expect(saveMock).toHaveBeenCalledTimes(1);
    expect(saveMock).toHaveBeenCalledWith(
      DOC_A.path,
      "preview",
      expect.objectContaining({ page: 6 }),
    );
    expect(result.current.viewMetaRef.current[DOC_A.path]).toBeUndefined();
  });
});
