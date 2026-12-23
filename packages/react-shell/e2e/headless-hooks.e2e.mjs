// Real-key, real-pointer checks of the @rightkit/platform-ui/headless hooks (0.2.2), configured the way
// ViewRight's locked markup needs them. The harness page (harness/hooks.tsx) renders its own markup and uses
// no app-shell component. platform-ui has no browser harness of its own, so its e2e lives here.
import { beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { eventually, has, useBrowser, buildHarness } from "./browser.mjs";

const ctx = useBrowser((dir) => buildHarness(dir, { dev: true }));
let page;

const open = async (query) => {
  await page.setViewport(1100, 720);
  // The previous page stays alive until the navigation commits: clear its ready flag so goto() waits for the new one.
  await page.eval("window.__ready = false").catch(() => undefined);
  await page.goto(`${ctx.origin}/hooks.html?${query}`);
  await page.frames();
};
const log = () => page.eval("document.getElementById('log').textContent");
const logLines = async () => (await log()).split("\n").filter(Boolean);
const exists = (sel) => page.eval(`Boolean(document.querySelector(${JSON.stringify(sel)}))`);
const activeId = () => page.eval("document.activeElement?.id || document.activeElement?.getAttribute('role') || document.activeElement?.tagName");
const attr = (sel, name) => page.eval(`document.querySelector(${JSON.stringify(sel)})?.getAttribute(${JSON.stringify(name)}) ?? null`);

describe("platform-ui headless hooks in real headless Chrome", { timeout: 60_000 }, () => {
  beforeEach(() => void (page = ctx.page));
  describe("menu family (useDismiss + useExitTransition + fitToViewport)", () => {
    const openMenu = async (query = "", at) => {
      await open(`demo=menu&${query}`);
      if (at) await page.clickAt(at.x, at.y, "right");
      else await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
    };

    it("a press outside (on the backdrop) closes: mousedown mode, then the layer unmounts after the exit", async () => {
      await openMenu();
      await page.clickAt(900, 500);
      await page.waitFor("!document.querySelector('[role=menu]')");
      assert.deepEqual(await logLines(), ["menu:exit-start", "menu:gone"]);
    });

    it("a press inside the panel does not close it (and mousedown default is prevented by the app's own markup)", async () => {
      await openMenu();
      // Press on one item and release on another: the press is inside the panel, and the click lands on the
      // panel itself (the items' common ancestor), so no item runs. A click on the panel's centre is a click
      // on "Copy", which closes the menu after its 80 ms exit: asserting right after such a click only held
      // while the DOM was read inside that exit.
      const first = await page.rect("[role=menu] button:first-child");
      const last = await page.rect("[role=menu] button:last-child");
      await page.drag(first.x + 20, first.y + 10, last.x + 20, last.y + 10);
      await page.quiet(300); // longer than the exit: a menu that had started to close would be gone
      assert.equal(await exists("[role=menu]"), true);
      assert.equal(await attr("[role=menu]", "data-closing"), "false");
      assert.deepEqual(await logLines(), []);
    });

    it("right-clicking the backdrop closes it and suppresses the native menu: no second menu opens", async () => {
      await openMenu();
      await page.clickAt(900, 500, "right");
      await page.waitFor("!document.querySelector('[role=menu]')");
      assert.equal(await exists("[role=menu]"), false);
    });

    it("Escape closes with the window capture listener and, configured like ViewRight, neither prevents nor stops it", async () => {
      await openMenu();
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=menu]')");
      const lines = await logLines();
      has(lines, "win-escape prevented=false");
      assert.equal(lines.some((l) => l.startsWith("doc-escape")), true); // not stopped
      has(lines, "menu:gone");
    });

    it("click-target mode: a click on the backdrop closes it; a drag from the panel to the sibling backdrop does not (the click lands on their common ancestor, as with a plain onClick on the scrim)", async () => {
      await openMenu("dismiss=click-target");
      const r = await page.rect("[role=menu] button");
      await page.drag(r.x + 20, r.y + 10, 900, 500);
      await page.quiet(300);
      assert.equal(await exists("[role=menu]"), true);
      await page.clickAt(900, 500);
      await page.waitFor("!document.querySelector('[role=menu]')");
    });

    it("listeners are gone after the menu closes: Escape no longer reaches the hook", async () => {
      await openMenu();
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=menu]')");
      await page.eval("document.getElementById('log').textContent = ''");
      await page.press("Escape");
      assert.deepEqual(await logLines(), ["doc-escape prevented=false"]);
    });
  });

  describe("modal family (useFocusTrap + useDismiss + useExitTransition)", () => {
    const openModal = async (query = "") => {
      await open(`demo=modal&${query}`);
      await page.click("#opener");
      await page.waitFor("document.querySelector('[role=dialog]')");
      await page.waitFor("document.activeElement?.closest('[role=dialog]')");
    };

    it("defaults (0.2.1): first control focused, Tab wraps both ways, Escape closes and restores focus to the opener", async () => {
      await openModal();
      assert.equal(await activeId(), "first");
      await page.press("Tab");
      await page.press("Tab");
      assert.equal(await activeId(), "last");
      await page.press("Tab");
      assert.equal(await activeId(), "first");
      await page.press("Tab", ["shift"]);
      assert.equal(await activeId(), "last");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      await eventually(async () => assert.equal(await activeId(), "opener"));
    });

    it("Escape defaults: prevented and stopped, so nothing beyond the window capture listener sees it", async () => {
      await openModal();
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      const lines = await logLines();
      has(lines, "win-escape prevented=true");
      assert.equal(lines.some((l) => l.startsWith("doc-escape")), false);
    });

    it("focus returns to the opener with captureOpener render (default) and effect, also when React's own autoFocus moved focus at commit", async () => {
      await openModal("raf=1");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      await eventually(async () => assert.equal(await activeId(), "opener"));
      await openModal("raf=1&capture=effect");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      // By then focus is in the dialog, so no opener is captured: the focus history knows the button (#1154).
      await eventually(async () => assert.equal(await activeId(), "opener"));
    });

    it("outside press modes: mousedown closes at once; click needs press and release outside; click-target closes after a drag from inside", async () => {
      const inside = async () => {
        const r = await page.rect("[role=dialog]");
        return { x: r.x + 20, y: r.y + 20 };
      };
      await openModal("outside=mousedown");
      await page.clickAt(30, 30);
      await page.waitFor("!document.querySelector('[role=dialog]')");

      await openModal("outside=click");
      const p = await inside();
      await page.drag(p.x, p.y, 30, 30);
      await page.quiet(300);
      assert.equal(await exists("[role=dialog]"), true);
      await page.drag(30, 30, p.x, p.y);
      await page.quiet(300);
      assert.equal(await exists("[role=dialog]"), true);
      await page.clickAt(30, 30);
      await page.waitFor("!document.querySelector('[role=dialog]')");

      await openModal("outside=click-target");
      const q2 = await inside();
      await page.drag(q2.x, q2.y, 30, 30);
      await page.waitFor("!document.querySelector('[role=dialog]')");
    });

    it("an inner click never dismisses in any mode", async () => {
      for (const mode of ["mousedown", "click", "click-target"]) {
        await openModal(`outside=${mode}`);
        await page.click("#mid");
        await page.quiet(250);
        assert.equal(await exists("[role=dialog]"), true, mode);
      }
    });
  });

  describe("palette family (useListNavigation + useExitTransition + useDismiss)", () => {
    const openPalette = async (query = "") => {
      await open(`demo=palette&${query}`);
      await page.click("#opener");
      await page.waitFor("document.querySelector('[role=dialog]')");
      await page.waitFor("document.activeElement?.id === 'q'");
    };
    const activeIdx = () => page.eval("[...document.querySelectorAll('[role=option]')].findIndex((e) => e.getAttribute('aria-selected') === 'true')");
    const descendant = () => attr("#q", "aria-activedescendant");

    it("ids and roles are the app's: aria-controls and option ids come from the options, not from the hook", async () => {
      await openPalette();
      assert.equal(await attr("#q", "role"), "combobox");
      assert.equal(await attr("#q", "aria-controls"), "vr-palette-results");
      assert.equal(await attr("[role=listbox]", "id"), "vr-palette-results");
      assert.equal(await descendant(), "vr-palette-option-0");
      assert.equal(await attr("[role=option]", "id"), "vr-palette-option-0");
    });

    it("ViewRight profile: ArrowDown clamps at the last item, ArrowUp at the first, Home/End stay with the caret", async () => {
      await openPalette();
      await page.type("open");
      assert.equal(await page.eval("document.querySelectorAll('[role=option]').length"), 3);
      for (let i = 0; i < 6; i++) await page.press("ArrowDown");
      assert.equal(await activeIdx(), 2);
      await page.press("ArrowUp");
      await page.press("ArrowUp");
      await page.press("ArrowUp");
      assert.equal(await activeIdx(), 0);
      await page.press("ArrowDown");
      await page.press("Home");
      assert.equal(await activeIdx(), 1);
      await page.press("End");
      assert.equal(await activeIdx(), 1);
    });

    it("ViewRight profile: the stored index survives a shrinking list (clamped on read) and comes back when the list grows", async () => {
      await openPalette();
      for (let i = 0; i < 10; i++) await page.press("ArrowDown");
      assert.equal(await activeIdx(), 10);
      await page.type("open");
      assert.equal(await descendant(), "vr-palette-option-2");
      await page.eval("(() => { const q = document.getElementById('q'); q.select(); })()");
      await page.press("Backspace");
      assert.equal(await activeIdx(), 10);
    });

    it("app profile: wraps, Home/End move the selection, and typing resets it to the first result", async () => {
      await openPalette("profile=app");
      await page.press("ArrowUp");
      assert.equal(await activeIdx(), 23);
      await page.press("ArrowDown");
      assert.equal(await activeIdx(), 0);
      await page.press("End");
      assert.equal(await activeIdx(), 23);
      await page.press("Home");
      assert.equal(await activeIdx(), 0);
      await page.press("ArrowDown");
      await page.press("ArrowDown");
      await page.type("c");
      assert.equal(await activeIdx(), 0);
    });

    it("hoverSelects always: every mouse move over an option selects it", async () => {
      await openPalette();
      const r = await page.rect("[role=option]:nth-child(4)");
      await page.moveTo(r.x + 10, r.y + 10);
      assert.equal(await activeIdx(), 3);
      await page.press("ArrowDown");
      assert.equal(await activeIdx(), 4);
      const r2 = await page.rect("[role=option]:nth-child(2)");
      await page.moveTo(r2.x + 10, r2.y + 10);
      assert.equal(await activeIdx(), 1);
    });

    it("hoverSelects after-pointer-move: a resting pointer does not take the keyboard selection back", async () => {
      await openPalette("profile=app");
      const r = await page.rect("[role=option]:nth-child(4)");
      await page.moveTo(r.x + 10, r.y + 10);
      assert.equal(await activeIdx(), 3);
      await page.press("ArrowDown");
      assert.equal(await activeIdx(), 4);
      await page.moveTo(r.x + 10, r.y + 10); // same coordinates: not a pointer move
      assert.equal(await activeIdx(), 4);
      await page.moveTo(r.x + 12, r.y + 10); // a real move
      assert.equal(await activeIdx(), 3);
    });

    it("emptyIndex: ArrowDown on an empty list then results arriving: clamp selects the first item, preserve selects nothing", async () => {
      await openPalette();
      await page.type("zzz");
      await page.press("ArrowDown");
      for (let i = 0; i < 3; i++) await page.press("Backspace");
      assert.equal(await activeIdx(), 0);

      await openPalette("emptyIndex=preserve");
      await page.type("zzz");
      await page.press("ArrowDown");
      for (let i = 0; i < 3; i++) await page.press("Backspace");
      assert.equal(await activeIdx(), -1);
      assert.equal(await descendant(), null);
      await page.press("ArrowDown");
      assert.equal(await activeIdx(), 0);
      await page.press("ArrowUp"); // at the first item, clamped
      assert.equal(await activeIdx(), 0);
    });

    it("emptyIndex preserve: ArrowUp from nothing selected goes to the first item", async () => {
      await openPalette("emptyIndex=preserve");
      await page.type("zzz");
      await page.press("ArrowDown");
      for (let i = 0; i < 3; i++) await page.press("Backspace");
      await page.press("ArrowUp");
      assert.equal(await activeIdx(), 0);
    });

    it("emptyIndex preserve: ArrowUp on an empty list stores 0, so the first row is selected when results arrive; ArrowDown still selects nothing", async () => {
      await openPalette("emptyIndex=preserve");
      await page.type("zzz");
      await page.press("ArrowUp");
      for (let i = 0; i < 3; i++) await page.press("Backspace");
      assert.equal(await activeIdx(), 0);
      assert.equal(await descendant(), "vr-palette-option-0");
      await openPalette("emptyIndex=preserve");
      await page.type("zzz");
      await page.press("ArrowDown");
      await page.press("ArrowUp"); // from the stored -1: 0
      for (let i = 0; i < 3; i++) await page.press("Backspace");
      assert.equal(await activeIdx(), 0);
      await openPalette("emptyIndex=preserve");
      await page.type("zzz");
      await page.press("ArrowUp");
      await page.press("ArrowDown"); // from 0 on an empty list: -1
      for (let i = 0; i < 3; i++) await page.press("Backspace");
      assert.equal(await activeIdx(), -1);
    });

    it("imeGuard: keys during a composition are ignored by default and handled with imeGuard false", async () => {
      const compose = `(() => { const q = document.getElementById('q'); q.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', isComposing: true, bubbles: true, cancelable: true })); })()`;
      await openPalette();
      await page.eval(compose);
      assert.equal(await activeIdx(), 0);
      await openPalette("ime=0");
      await page.eval(compose);
      assert.equal(await activeIdx(), 1);
    });

    it("scrollOn: a list length change re-scrolls to the active option only with active-or-length", async () => {
      const run = async (query) => {
        await openPalette(query);
        for (let i = 0; i < 10; i++) await page.press("ArrowDown");
        await page.eval("document.querySelector('[role=listbox]').scrollTop = 0");
        await page.type("Command 1"); // 24 -> 11 items, the stored index 10 is still valid: same option id
        await page.frames();
        return page.eval(`(() => { const l = document.querySelector('[role=listbox]').getBoundingClientRect(); const o = document.querySelector('[aria-selected=true]').getBoundingClientRect(); return o.top >= l.top - 1 && o.bottom <= l.bottom + 1; })()`);
      };
      assert.equal(await run(""), false);
      assert.equal(await run("scrollOn=active-or-length"), true);
    });

    it("scrollIntoView keeps the active option visible while arrowing past the fold", async () => {
      await openPalette();
      for (let i = 0; i < 18; i++) await page.press("ArrowDown");
      const visible = await page.eval(`(() => { const l = document.querySelector('[role=listbox]').getBoundingClientRect(); const o = document.querySelector('[aria-selected=true]').getBoundingClientRect(); return o.top >= l.top - 1 && o.bottom <= l.bottom + 1; })()`);
      assert.equal(visible, true);
    });

    it("Enter runs the highlighted item synchronously with the exit start, once; Escape inside the dialog closes without running", async () => {
      await openPalette();
      await page.type("reopen");
      await page.press("Enter");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      assert.deepEqual((await logLines()).filter((l) => l.startsWith("run")), ["run Reopen closed tab"]);
      await openPalette();
      await page.eval("document.getElementById('log').textContent = ''");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      const lines = await logLines();
      assert.equal(lines.some((l) => l.startsWith("run")), false);
      // Element-scoped Escape with stopPropagation off: the page still sees it, and it was prevented.
      has(lines, "doc-escape prevented=true");
    });

    it("a click on an option runs it; a click on the backdrop closes (click-target)", async () => {
      await openPalette();
      await page.click("[role=option]:nth-child(2)");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      has(await logLines(), "run Open URL");
      await openPalette();
      await page.clickAt(30, 30);
      await page.waitFor("!document.querySelector('[role=dialog]')");
    });
  });

  describe("React StrictMode (development build: effects run twice)", () => {
    it("modal: focus lands on the first control, is not yanked back to the opener by the simulated cleanup, and is restored on the real close", async () => {
      await open("demo=modal&strict=1&raf=1");
      await page.click("#opener");
      await page.waitFor("document.querySelector('[role=dialog]')");
      await page.waitFor("window.__observerMounts === 2 && document.activeElement?.id === 'first'");
      assert.equal(await page.eval("window.__observerMounts"), 2); // one mount, effects ran twice: StrictMode is live
      assert.equal(await activeId(), "first");
      await page.press("Tab");
      assert.equal(await activeId(), "mid");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      await eventually(async () => assert.equal(await activeId(), "opener"));
    });

    it("effect capture: closing returns focus to the real opener, not to the first control the simulated remount recorded", async () => {
      for (const query of ["demo=modal&strict=1&capture=effect", "demo=modal&strict=1&capture=effect&when=always&restore=sync"]) {
        await open(query);
        await page.click("#opener");
        await page.waitFor("document.querySelector('[role=dialog]')");
        await page.waitFor("window.__observerMounts === 2 && document.activeElement?.id === 'first'");
        assert.equal(await page.eval("window.__observerMounts"), 2, query);
        assert.equal(await activeId(), "first", query);
        await page.press("Escape");
        await page.waitFor("!document.querySelector('[role=dialog]')");
        await eventually(async () => assert.equal(await activeId(), "opener", query));
      }
    });

    it("render capture with restoreWhen always and sync timing also returns to the opener", async () => {
      await open("demo=modal&strict=1&when=always&restore=sync");
      await page.click("#opener");
      await page.waitFor("document.querySelector('[role=dialog]')");
      await eventually(async () => assert.equal(await activeId(), "first"));
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      await eventually(async () => assert.equal(await activeId(), "opener"));
    });

    it("menu: the simulated unmount does not close the open menu or leave a stray timer; the real close still exits once", async () => {
      await open("demo=menu&strict=1&exit=200");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.quiet(500);
      assert.equal(await exists("[role=menu]"), true);
      await page.clickAt(900, 500);
      await page.waitFor("!document.querySelector('[role=menu]')");
      assert.deepEqual((await logLines()).filter((l) => l === "menu:exit-start" || l === "menu:gone"), ["menu:exit-start", "menu:gone"]);
    });

    it("palette: Enter runs the item once", async () => {
      await open("demo=palette&strict=1");
      await page.click("#opener");
      await page.waitFor("document.querySelector('[role=dialog]')");
      await page.type("reopen");
      await page.press("Enter");
      await page.waitFor("!document.querySelector('[role=dialog]')");
      assert.deepEqual((await logLines()).filter((l) => l.startsWith("run")), ["run Reopen closed tab"]);
    });
  });
});
