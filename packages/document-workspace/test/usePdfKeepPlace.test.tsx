// @vitest-environment jsdom
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { pdfPlaceAtTop, usePdfKeepPlace } from "../src/documents/pdf/usePdfKeepPlace";

const PAGES = 50;
const GAP = 16;
const PADDING = 24;

/** The viewer's column of pages: a fixed gap between them and page heights that follow the scale. */
function pages(baseHeight = 800) {
  const root = document.createElement("div");
  const view = { scale: 1 };
  const slots = new Map<number, HTMLElement>();
  root.getBoundingClientRect = () => ({ top: 100 }) as DOMRect;
  for (let page = 1; page <= PAGES; page++) {
    const slot = document.createElement("div");
    slot.getBoundingClientRect = () => {
      const height = baseHeight * view.scale;
      const top = 100 + PADDING + (page - 1) * (height + GAP) - root.scrollTop;
      return { top, height, bottom: top + height } as DOMRect;
    };
    slots.set(page, slot);
  }
  const goTo = (page: number, share = 0) => {
    root.scrollTop = PADDING + (page - 1) * (baseHeight * view.scale + GAP) + share * baseHeight * view.scale;
  };
  return { root, view, slots, goTo };
}

function mount(doc: ReturnType<typeof pages>) {
  const scrollRef = { current: doc.root as HTMLDivElement };
  const slotRefs = { current: doc.slots };
  return renderHook(({ scale }) => usePdfKeepPlace({ scrollRef, slotRefs, ready: true, scale }), {
    initialProps: { scale: doc.view.scale },
  });
}

afterEach(cleanup);

describe("usePdfKeepPlace", () => {
  it("shows the restored page when fit-to-width comes after the restore (ViewRight, 27 December 2026)", () => {
    const doc = pages();
    const { result, rerender } = mount(doc);
    doc.goTo(7);
    result.current(); // before its scroll event
    doc.view.scale = 1.82;
    rerender({ scale: 1.82 });
    expect(pdfPlaceAtTop(doc.root, doc.slots)).toMatchObject({ page: 7 });
    expect(pdfPlaceAtTop(doc.root, doc.slots)?.share).toBeCloseTo(0, 2);
  });

  it("keeps the spot inside a page through a zoom in and out", () => {
    const doc = pages();
    const { rerender } = mount(doc);
    doc.goTo(20, 0.4);
    doc.root.dispatchEvent(new Event("scroll"));
    for (const scale of [1.5, 0.5, 1]) {
      doc.view.scale = scale;
      rerender({ scale });
      doc.root.dispatchEvent(new Event("scroll"));
      const place = pdfPlaceAtTop(doc.root, doc.slots);
      expect(place?.page).toBe(20);
      expect(place?.share).toBeCloseTo(0.4, 2);
    }
  });

  it("stays at the very top of the document", () => {
    const doc = pages();
    const { result, rerender } = mount(doc);
    result.current();
    doc.view.scale = 2;
    rerender({ scale: 2 });
    expect(doc.root.scrollTop).toBe(0);
  });

  it("does not scroll before a place is known", () => {
    const doc = pages();
    const { rerender } = mount(doc);
    doc.root.scrollTop = 5000;
    doc.view.scale = 2;
    rerender({ scale: 2 });
    expect(doc.root.scrollTop).toBe(5000);
  });
});
