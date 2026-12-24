// jsdom has no layout: give the paged editor the browser objects it looks for.
class Observer {
  observe() {}
  unobserve() {}
  disconnect() {}
}
globalThis.ResizeObserver ??= Observer as unknown as typeof ResizeObserver;
globalThis.IntersectionObserver ??= Observer as unknown as typeof IntersectionObserver;
Element.prototype.scrollTo ??= () => {};
Element.prototype.scrollIntoView ??= () => {};
// jsdom has no FontFaceSet: the layout listens to it for fonts that finish loading.
if (!document.fonts) {
  const fonts = Object.assign(new EventTarget(), { ready: Promise.resolve(), status: "loaded", check: () => true, load: async () => [] });
  Object.defineProperty(document, "fonts", { value: fonts, configurable: true });
}
// jsdom has no canvas: the layout measures text with one. Every letter is half its font size wide.
const context = {
  font: "10px serif",
  measureText(text: string) {
    const size = Number(/([\d.]+)px/.exec(this.font)?.[1] ?? 10);
    return { width: (text.length * size) / 2, fontBoundingBoxAscent: size * 0.8, fontBoundingBoxDescent: size * 0.2, actualBoundingBoxAscent: size * 0.8, actualBoundingBoxDescent: size * 0.2 };
  },
};
HTMLCanvasElement.prototype.getContext = (() => context) as unknown as typeof HTMLCanvasElement.prototype.getContext;
Range.prototype.getBoundingClientRect ??= () => new DOMRect();
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
