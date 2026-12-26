// The pane in a page: output arrives after the pane is drawn.
import { after, test } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>", { url: "http://localhost/" });
for (const [key, value] of Object.entries({
  window: dom.window,
  document: dom.window.document,
  localStorage: dom.window.localStorage,
  IS_REACT_ACT_ENVIRONMENT: true,
})) {
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
}
const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useTerminalPaneLayout } = await import("@rightkit/terminal-ui/hooks/useTerminalPaneLayout");

// A page without layout measures nothing: each line is 10 high and the pane shows 50.
Object.defineProperty(dom.window.HTMLElement.prototype, "scrollHeight", {
  configurable: true,
  get() {
    return this.textContent.split("\n").length * 10;
  },
});
let shown = 50;
Object.defineProperty(dom.window.HTMLElement.prototype, "clientHeight", { configurable: true, get: () => shown });

const root = createRoot(dom.window.document.getElementById("root"));
after(async () => act(async () => root.unmount()));
const Pane = ({ text }) => {
  const { outputRef } = useTerminalPaneLayout({ storageKey: "test.pane", processes: [], selectedProcessId: null });
  return createElement("div", { ref: outputRef }, text);
};
const lines = (count) => Array.from({ length: count }, (_, index) => `line ${index}`).join("\n");

test("output that arrives later is followed until the reader scrolls up", async () => {
  const draw = (count) => act(async () => root.render(createElement(Pane, { text: lines(count) })));
  await draw(1);
  await draw(40);
  const node = dom.window.document.getElementById("root").firstChild;
  assert.equal(node.scrollTop, 400);
  // A smaller pane scrolls nothing: it is still following.
  shown = 30;
  await draw(50);
  assert.equal(node.scrollTop, 500);
  node.scrollTop = 100;
  node.dispatchEvent(new dom.window.Event("scroll"));
  await draw(60);
  assert.equal(node.scrollTop, 100);
});
