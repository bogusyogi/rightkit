// @vitest-environment jsdom
import { cleanup, render, renderHook } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { PdfViewerBody } from "../src/documents/pdf/PdfViewerBody";
import { resolveInitialPdfView } from "../src/documents/pdf/usePdfDocumentLoader";
import { usePdfFit } from "../src/documents/pdf/usePdfFit";

beforeAll(() => {
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(cleanup);

describe("PDF restore and fit-width geometry (ViewRight #412)", () => {
  it("disables CSS transitions on page slots so reduced-motion 0.01ms rules cannot defer scale layout", () => {
    const scrollRef = { current: null as HTMLDivElement | null };
    const slotRefs = { current: new Map<number, HTMLDivElement>() };
    const { container } = render(
      <PdfViewerBody
        panel={null}
        outline={null}
        pdfDoc={null}
        numPages={10}
        current={1}
        rotation={0}
        base={{ w: 612, h: 792 }}
        pageSizes={new Map()}
        scale={1.8235294117647058}
        renderErrors={new Map()}
        ocrLinesByPage={new Map()}
        scrollRef={scrollRef}
        slotRefs={slotRefs}
        onSelectDestination={() => {}}
        onSelectPage={() => {}}
      />,
    );
    const slot7 = container.querySelector<HTMLElement>('[data-page="7"]');
    expect(slot7).not.toBeNull();
    // Host reduced-motion rules like `* { transition-duration: 0.01ms !important }` inherit
    // `transition-property: all`, causing Chromium to keep the old height for one frame after a
    // scale change and stranding scrollIntoView / usePdfKeepPlace at the scale-1 offset.
    expect(slot7?.style.transitionProperty).toBe("none");
  });

  it("seeds saved scale alongside fit mode on reopen so slots mount at the restored zoom", () => {
    const saved = resolveInitialPdfView({
      page: 7,
      scale: 1.8235294117647058,
      fit: "width",
      rotation: 0,
    });
    expect(saved.fitMode).toBe("width");
    expect(saved.scale).toBeCloseTo(1.8235, 4);
    expect(saved.rotation).toBe(0);
  });

  it("does not clamp scale to 0.25 when the PDF scroll container is hidden or unlaid-out", () => {
    const el = document.createElement("div");
    Object.defineProperty(el, "clientWidth", { value: 0, configurable: true });
    Object.defineProperty(el, "clientHeight", { value: 0, configurable: true });
    const setScale = vi.fn();
    renderHook(() =>
      usePdfFit({
        scrollRef: { current: el },
        base: { w: 612, h: 792 },
        rotation: 0,
        fitMode: "width",
        setScale,
      }),
    );
    expect(setScale).not.toHaveBeenCalled();
  });

  it("computes fit-to-width scale from the live scroll container width", () => {
    const el = document.createElement("div");
    Object.defineProperty(el, "clientWidth", { value: 1164, configurable: true });
    Object.defineProperty(el, "clientHeight", { value: 768, configurable: true });
    const setScale = vi.fn();
    renderHook(() =>
      usePdfFit({
        scrollRef: { current: el },
        base: { w: 612, h: 792 },
        rotation: 0,
        fitMode: "width",
        setScale,
      }),
    );
    expect(setScale).toHaveBeenCalledTimes(1);
    expect(setScale.mock.calls[0]?.[0]).toBeCloseTo((1164 - 48) / 612, 4);
  });
});
