// The lock notice on a page: a closed shadow root, mounted once, mounted again if the page removed it, and removed.
import { test } from "node:test";
import assert from "node:assert/strict";
import { pageNotice } from "./page.js";

test("page notice: one closed shadow root, remounted when detached, removed on hide", () => {
  const mounted: FakeHost[] = [];
  const modes: string[] = [];
  const styles: [string, string][] = [];
  interface FakeHost { isConnected: boolean; bar?: { textContent: string }; attachShadow(o: { mode: string }): unknown; remove(): void }
  const element = () => {
    const node: FakeHost & Record<string, unknown> = {
      isConnected: false,
      textContent: "",
      style: { setProperty: (name: string, value: string) => void styles.push([name, value]) },
      setAttribute: () => {},
      attachShadow: (o: { mode: string }) => {
        modes.push(o.mode);
        return { append: (bar: { textContent: string }) => { node.bar = bar; } };
      },
      remove: () => { node.isConnected = false; },
    };
    return node;
  };
  const target = globalThis as unknown as { document?: unknown };
  const before = target.document;
  target.document = { createElement: element, documentElement: { append: (host: FakeHost) => { host.isConnected = true; mounted.push(host); } } };
  try {
    const show = pageNotice({ text: "notice", style: { color: "red" } });
    show(true);
    show(true);
    assert.deepEqual([mounted.length, modes, mounted[0]?.bar?.textContent], [1, ["closed"], "notice"]);
    assert.deepEqual(styles, [["all", "initial"], ["color", "red"]]);
    mounted[0]?.remove();
    show(true);
    assert.equal(mounted.length, 2);
    show(false);
    assert.equal(mounted[1]?.isConnected, false);
  } finally {
    target.document = before;
  }
});
