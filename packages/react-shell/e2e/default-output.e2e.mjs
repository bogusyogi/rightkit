// Past bugs seen only in a real browser: a menu's shortcut label followed the host instead of the provider, and
// the toast stack's centring stacked with a host translate utility (0.6.1).
import { beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { useBrowser, buildHarness } from "./browser.mjs";

const ctx = useBrowser((dir) => buildHarness(dir));
let page;

const open = async (query) => {
  await page.setViewport(1100, 720);
  await page.goto(`${ctx.origin}/index.html?${query}`);
  await page.waitFor("window.__rkReady === true");
};
describe("default output is pinned in a real browser", { timeout: 60_000 }, () => {
  beforeEach(() => void (page = ctx.page));
  // The shell's platform comes from the provider, not from the browser that happens to run the page:
  // each runner renders one of these two against its own host.
  it("a context menu's shortcut label follows the provider's platform, whatever the host", async () => {
    for (const [platform, label] of [["macos", "\u2318"], ["windows", "Ctrl"]]) {
      await open(`p=${platform}&t=light`);
      await page.click("#row-a", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      const keys = await page.eval("[...document.querySelectorAll('.rk-menu kbd')].map((k) => k.textContent)");
      assert.ok((keys.length) > (0), `expected ${keys.length} > ${0}`);
      assert.equal(keys[0], label, platform);
      await page.press("Escape");
    }
  });

  describe("toast stack centring (0.6.1)", () => {
    const rectOf = () => page.eval(`(() => { const r = document.querySelector('[data-rk-toasts]').getBoundingClientRect(); return { left: r.left, width: r.width, top: r.top }; })()`);
    const withToast = async () => {
      await open("p=macos&t=light");
      await page.click("#b-ok");
      await page.waitFor("document.querySelector('.rk-toast--success')");
      await page.waitFor("document.getAnimations().length === 0");
    };
    const inject = (css) => page.eval(`(() => { const s = document.createElement('style'); s.id = 'probe'; s.textContent = ${JSON.stringify(css)}; document.head.appendChild(s); })()`);
    const clearProbe = () => page.eval("document.getElementById('probe')?.remove()");

    it("sits in the horizontal centre of the viewport with no transform", async () => {
      await withToast();
      const r = await rectOf();
      assert.ok((Math.abs(r.left + r.width / 2 - 550)) < (0.5), `expected ${Math.abs(r.left + r.width / 2 - 550)} < ${0.5}`);
      assert.equal(await page.eval("getComputedStyle(document.querySelector('[data-rk-toasts]')).transform"), "none");
    });

    it("a host `-translate-x-1/2` utility (the `translate` property) no longer stacks with the centring", async () => {
      await withToast();
      const base = await rectOf();
      // Tailwind 4 emits `translate: var(--tw-translate-x) var(--tw-translate-y)` in @layer utilities.
      await inject("@layer utilities { .tw-center { --tw-translate-x: -50%; --tw-translate-y: 0; translate: var(--tw-translate-x) var(--tw-translate-y); } }");
      await page.eval("document.querySelector('[data-rk-toasts]').classList.add('tw-center')");
      assert.deepEqual(await rectOf(), base);
      // The 0.5.1 transform centring plus the same utility moved the stack by half its width (the defect).
      await inject("[data-rk-toasts]{transform:translateX(-50%) !important}");
      assert.ok(Math.abs(((await rectOf()).left) - (base.left - base.width / 2)) < 0.5, "not close: " + (base.left - base.width / 2));
      await clearProbe();
    });

    it("a host can move the centring with --rk-toast-translate", async () => {
      await withToast();
      const base = await rectOf();
      await page.eval("document.querySelector('[data-rk-toasts]').style.setProperty('--rk-toast-translate', '0 0')");
      assert.ok(Math.abs(((await rectOf()).left) - (base.left + base.width / 2)) < 0.5, "not close: " + (base.left + base.width / 2));
      await page.eval("document.querySelector('[data-rk-toasts]').style.setProperty('--rk-toast-translate', 'none')");
      assert.ok(Math.abs(((await rectOf()).left) - (base.left + base.width / 2)) < 0.5, "not close: " + (base.left + base.width / 2));
    });
  });
});
