// ToastViewport releases the bus's bookkeeping on every removal: a toast the bus still counts as live would be
// deduplicated away, or count against `max`, forever. Real React, real timers, the real bus.
import { beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { buildHarness, eventually, useBrowser } from "./browser.mjs";

const ctx = useBrowser((dir) => buildHarness(dir));
let page;

const open = async (query) => {
  await page.goto(`${ctx.origin}/variants.html?demo=toast&exit=10&${query}`);
  await page.waitFor("document.querySelector('[data-rk-toasts]')");
  await page.frames(); // the viewport subscribes in an effect
};
const push = (message) => page.eval(`window.__bus.push(${JSON.stringify(message)})`);
const listen = () => page.eval("(() => { window.__events = []; window.__bus.subscribe((e) => window.__events.push(e.type)); })()");
const events = () => page.eval("window.__events");
const rows = () => page.eval("[...document.querySelectorAll('.rk-toast__msg')].map((e) => e.textContent)");
const shows = (expected) => eventually(async () => assert.deepEqual(await rows(), expected));

describe("ToastViewport releases bus bookkeeping", { timeout: 60_000 }, () => {
  beforeEach(() => void (page = ctx.page));

  it("timer expiry frees the dedupe slot, so the same message shows again", async () => {
    await open("busDedupe=1&ttl=500");
    const first = await push("Saved");
    await shows(["Saved"]);
    await shows([]);
    assert.notEqual(await push("Saved"), first);
    await shows(["Saved"]);
  });

  it("an expiry dismisses on the bus once, without echoing to other subscribers", async () => {
    await open("ttl=100");
    await listen();
    await push("x");
    await shows(["x"]);
    await shows([]);
    await page.quiet(200); // an echo would follow the removal
    assert.deepEqual(await events(), ["push", "dismiss"]);
  });

  it("eviction beyond maxVisible, and unmount, release the bus entries", async () => {
    await open("busDedupe=1&ttl=0&max=1");
    const a = await push("a");
    await push("b");
    await shows(["b"]);
    const again = await push("a"); // "a" was evicted, so it is not live and must show again
    assert.notEqual(again, a);
    await shows(["a"]);
    await page.eval("window.__unmount()");
    await shows([]);
    await listen();
    assert.notEqual(await push("a"), again, "the unmounted row is no longer live");
    assert.deepEqual(await events(), ["push"]);
  });

  it("a dedupe=newest replacement does not stay live in the bus", async () => {
    await open("ttl=0&dedupe=newest");
    const first = await push("same");
    await shows(["same"]);
    await push("same");
    await shows(["same"]);
    await page.eval(`window.__bus.dismiss(${first})`);
    await listen();
    await page.eval(`window.__bus.dismiss(${first + 1})`); // the replacement was already released: no event
    assert.deepEqual(await events(), []);
  });
});
