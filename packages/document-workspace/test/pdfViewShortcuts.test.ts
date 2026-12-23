// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";

vi.mock("../src/documents/pdf/pdfShared", () => ({
  clampScale: (value: number) => value,
  ZOOM_MAX: 5,
  ZOOM_MIN: 0.1,
}));

import { createPdfViewShortcuts } from "../src/documents/pdf/usePdfViewControls";

function press(
  registry: ReturnType<typeof createPdfViewShortcuts>,
  init: KeyboardEventInit,
  target?: Element,
): { handled: boolean; event: KeyboardEvent } {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  if (target) Object.defineProperty(event, "target", { value: target });
  return { handled: registry.handle(event), event };
}

function setup(homeEnd = true) {
  const calls = { home: 0, end: 0, fit: 0, zoom: [] as number[] };
  const registry = createPdfViewShortcuts({
    homeEnd: () => homeEnd,
    goHome: () => void calls.home++,
    goEnd: () => void calls.end++,
    zoomBy: (delta) => void calls.zoom.push(delta),
    fitWidth: () => void calls.fit++,
  });
  return { registry, calls };
}

describe("PDF view shortcuts", () => {
  it("zooms in on Ctrl+= and on the plus key (Ctrl+Shift+=), with Meta too", () => {
    const { registry, calls } = setup();
    expect(press(registry, { key: "=", code: "Equal", ctrlKey: true }).handled).toBe(true);
    expect(press(registry, { key: "+", code: "Equal", ctrlKey: true, shiftKey: true }).handled).toBe(true);
    expect(press(registry, { key: "=", code: "Equal", metaKey: true }).handled).toBe(true);
    expect(calls.zoom).toEqual([0.15, 0.15, 0.15]);
  });

  it("zooms out on Ctrl+- and fits width on Ctrl+0, preventing the browser default", () => {
    const { registry, calls } = setup();
    const out = press(registry, { key: "-", code: "Minus", ctrlKey: true });
    const fit = press(registry, { key: "0", code: "Digit0", ctrlKey: true });
    expect(out.event.defaultPrevented).toBe(true);
    expect(fit.event.defaultPrevented).toBe(true);
    expect(calls.zoom).toEqual([-0.15]);
    expect(calls.fit).toBe(1);
  });

  it("jumps with Home and End only while the scroll pane has focus", () => {
    const focused = setup(true);
    press(focused.registry, { key: "Home", code: "Home" });
    press(focused.registry, { key: "End", code: "End" });
    expect(focused.calls.home).toBe(1);
    expect(focused.calls.end).toBe(1);

    const elsewhere = setup(false);
    expect(press(elsewhere.registry, { key: "Home", code: "Home" }).handled).toBe(false);
    expect(elsewhere.calls.home).toBe(0);
  });

  it("leaves keys alone inside a text field", () => {
    const { registry, calls } = setup();
    const input = document.createElement("input");
    document.body.append(input);
    const result = press(registry, { key: "=", code: "Equal", ctrlKey: true }, input);
    expect(result.handled).toBe(false);
    expect(result.event.defaultPrevented).toBe(false);
    expect(calls.zoom).toEqual([]);
    input.remove();
  });

  it("keeps the old modifier tolerance: Shift, Alt and Ctrl+Meta together still match", () => {
    const { registry, calls } = setup();
    expect(press(registry, { key: "-", code: "Minus", ctrlKey: true, shiftKey: true }).handled).toBe(true);
    expect(press(registry, { key: "=", code: "Equal", ctrlKey: true, altKey: true }).handled).toBe(true);
    expect(press(registry, { key: "0", code: "Digit0", ctrlKey: true, metaKey: true }).handled).toBe(true);
    expect(press(registry, { key: "0", code: "Digit0", ctrlKey: true, shiftKey: true }).handled).toBe(true);
    expect(press(registry, { key: "Home", code: "Home", shiftKey: true }).handled).toBe(true);
    expect(press(registry, { key: "End", code: "End", ctrlKey: true }).handled).toBe(true);
    expect(calls.zoom).toEqual([-0.15, 0.15]);
    expect(calls.fit).toBe(2);
    expect(calls.home).toBe(1);
    expect(calls.end).toBe(1);
  });

  it("still acts on an already-prevented event and during IME composition", () => {
    const { registry, calls } = setup();
    const prevented = new KeyboardEvent("keydown", {
      key: "=",
      code: "Equal",
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    prevented.preventDefault();
    expect(registry.handle(prevented)).toBe(true);
    const composing = new KeyboardEvent("keydown", {
      key: "-",
      code: "Minus",
      ctrlKey: true,
      isComposing: true,
      bubbles: true,
      cancelable: true,
    });
    expect(registry.handle(composing)).toBe(true);
    expect(calls.zoom).toEqual([0.15, -0.15]);
  });

  it("does not act without Ctrl or Meta, and ignores unrelated chords", () => {
    const { registry, calls } = setup();
    expect(press(registry, { key: "=", code: "Equal" }).handled).toBe(false);
    expect(press(registry, { key: "=", code: "Equal", altKey: true }).handled).toBe(false);
    expect(press(registry, { key: "a", code: "KeyA", ctrlKey: true }).handled).toBe(false);
    expect(calls.zoom).toEqual([]);
  });
});
