import { test } from "node:test";
import assert from "node:assert/strict";
import { blockNativeContextMenu } from "./context-menu.js";
import { relativeTimeFrom } from "./time.js";

const NOW = 1_000_000_000_000;
const ago = (seconds: number) => NOW - seconds * 1000;

test("relative time thresholds, singular and plural, and a future time reads as just now", () => {
  const cases: [number, string][] = [
    [0, "just now"], [59, "just now"], [60, "1 minute ago"], [150, "3 minutes ago"], [3600, "1 hour ago"],
    [7200, "2 hours ago"], [86400, "1 day ago"], [3 * 86400, "3 days ago"], [-5, "just now"],
  ];
  for (const [seconds, text] of cases) assert.equal(relativeTimeFrom(ago(seconds), NOW), text, String(seconds));
});

test("the native context menu is blocked in the capture phase, once per document, until uninstalled", () => {
  const handlers: { fn: (event: any) => void; capture: unknown }[] = [];
  const doc: any = {
    addEventListener: (_type: string, fn: (event: any) => void, capture: unknown) => void handlers.push({ fn, capture }),
    removeEventListener: (_type: string, fn: (event: any) => void) => {
      const i = handlers.findIndex((h) => h.fn === fn);
      if (i >= 0) handlers.splice(i, 1);
    },
  };
  const first = blockNativeContextMenu(doc);
  assert.equal(blockNativeContextMenu(doc), first);
  assert.equal(handlers.length, 1);
  assert.equal(handlers[0].capture, true);
  let prevented = false;
  handlers[0].fn({ preventDefault: () => (prevented = true) });
  assert.ok(prevented);
  first();
  assert.equal(handlers.length, 0);
  assert.doesNotThrow(() => blockNativeContextMenu(undefined)());
});
