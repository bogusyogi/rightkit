// Real-browser check of the reduced-motion default and its explicit opt-out (data-rk-motion="full").
import { before, describe, it } from "node:test";
import assert from "node:assert/strict";
import { useBrowser, buildHarness } from "./browser.mjs";

const ctx = useBrowser((dir) => buildHarness(dir));
let page;

const animation = (selector) => page.eval(`getComputedStyle(document.querySelector(${JSON.stringify(selector)})).animationName`);

describe("reduced motion in real headless Chrome", { timeout: 60_000 }, () => {
  // In the suite, not beside `useBrowser`: hooks at the top level start at once, before there is a page.
  before(async () => {
    page = ctx.page;
    await page.goto(`${ctx.origin}/variants.html?`);
    await page.eval(`(() => { const t = document.createElement("div"); t.id = "probe"; t.className = "rk-toast"; document.body.appendChild(t); })()`);
  });
  it("animates when the OS has no preference", async () => {
    await page.setReducedMotion("no-preference");
    assert.equal(await animation("#probe"), "rk-toast-in");
  });
  it("stops animations under prefers-reduced-motion by default", async () => {
    await page.setReducedMotion("reduce");
    assert.equal(await animation("#probe"), "none");
  });
  it("data-rk-motion=\"full\" on the root, an ancestor or the element opts out; any other value does not", async () => {
    await page.setReducedMotion("reduce");
    await page.eval(`document.documentElement.setAttribute("data-rk-motion", "full")`);
    assert.equal(await animation("#probe"), "rk-toast-in");
    await page.eval(`document.documentElement.setAttribute("data-rk-motion", "reduced")`);
    assert.equal(await animation("#probe"), "none");
    await page.eval(`document.documentElement.removeAttribute("data-rk-motion"); document.querySelector("#probe").setAttribute("data-rk-motion", "full")`);
    assert.equal(await animation("#probe"), "rk-toast-in");
    await page.eval(`document.querySelector("#probe").removeAttribute("data-rk-motion")`);
    assert.equal(await animation("#probe"), "none");
  });
});
