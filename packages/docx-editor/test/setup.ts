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
