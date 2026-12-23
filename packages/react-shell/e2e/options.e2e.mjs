// Real-browser checks for the opt-in 0.6.0 options: each option alone and in the combinations a locked
// UI (ViewRight) needs, with keyboard, focus and Escape still working.
import { beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { has, lacks, useBrowser, buildHarness } from "./browser.mjs";

const ctx = useBrowser((dir) => buildHarness(dir));
let page;

const open = async (query) => {
  await page.setViewport(1100, 720);
  await page.goto(`${ctx.origin}/variants.html?${query}`);
};
const log = () => page.eval("document.getElementById('log').textContent");
const count = (sel) => page.eval(`document.querySelectorAll(${JSON.stringify(sel)}).length`);
const attr = (sel, name) => page.eval(`document.querySelector(${JSON.stringify(sel)})?.getAttribute(${JSON.stringify(name)}) ?? null`);
const openMenu = async (query) => {
  await open(`demo=menu&${query}`);
  await page.click("#area", "right");
  await page.waitFor("document.querySelector('[role=menu]')");
};
const activeLabel = () => page.eval("document.querySelector('.rk-menu__item.is-active .rk-menu__label')?.textContent ?? null");

describe("opt-in options in real headless Chrome", { timeout: 60_000 }, () => {
  beforeEach(() => void (page = ctx.page));
  describe("ContextMenu", () => {
    it("defaults: div rows with aria-disabled, lead column, first row highlighted, focus on the menu", async () => {
      await openMenu("");
      assert.equal(await page.eval("document.querySelector('.rk-menu__item').tagName"), "DIV");
      assert.equal(await attr(".rk-menu__item", "aria-disabled"), "true");
      assert.equal(await count(".rk-menu__lead"), 4);
      assert.equal(await activeLabel(), "Copy");
      assert.equal(await page.eval("document.activeElement === document.querySelector('[role=menu]')"), true);
    });

    it("itemAs=button: button[role=menuitem] with native disabled; disabled rows cannot run; clicking an enabled row runs it", async () => {
      await openMenu("itemAs=button");
      assert.deepEqual(await page.eval("[...document.querySelectorAll('.rk-menu__item')].map((e) => e.tagName + ':' + e.getAttribute('role') + ':' + e.getAttribute('type'))"), Array(4).fill("BUTTON:menuitem:button"));
      assert.equal(await page.eval("document.querySelector('.rk-menu__item').disabled"), true);
      assert.equal(await attr(".rk-menu__item", "aria-disabled"), null);
      assert.equal(await page.eval("document.querySelectorAll('.rk-menu__item[tabindex=\"-1\"]').length"), 4);
      await page.click(".rk-menu__item:first-child"); // disabled: nothing happens, menu stays
      assert.equal(await count("[role=menu]"), 1);
      await page.press("ArrowDown"); // Copy -> Paste (Cut disabled is skipped)
      assert.equal(await activeLabel(), "Paste");
      await page.eval("[...document.querySelectorAll('.rk-menu__item')].find((e) => e.textContent.includes('Select all')).click()");
      await page.waitFor("!document.querySelector('[role=menu]')");
      has(await log(), "menu:all");
    });

    it("showLead=false drops the lead column only", async () => {
      await openMenu("lead=0");
      assert.equal(await count(".rk-menu__lead"), 0);
      assert.equal(await count(".rk-menu__label"), 4);
    });

    it("scrimClassName lands on the scrim", async () => {
      await openMenu("scrim=my-scrim");
      assert.equal(await count(".rk-menu-scrim.my-scrim"), 1);
    });

    it("renderItem replaces row content but keeps role, state classes and keyboard", async () => {
      await openMenu("render=1");
      assert.equal(await count(".rk-menu__item > i.custom-row"), 4);
      assert.equal(await count(".rk-menu__lead"), 0);
      assert.equal(await page.eval("document.querySelector('.rk-menu__item.is-active i').textContent"), "Copy");
      await page.press("Enter");
      await page.waitFor("!document.querySelector('[role=menu]')");
      has(await log(), "menu:copy");
    });

    it("autoFocus=false: focus and selection stay in the field, yet arrows, Home/End, Enter and Escape drive the menu", async () => {
      await open("demo=menu&autoFocus=0");
      const openFromKeyboardContext = () => page.eval("document.getElementById('area').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 120, clientY: 120 }))");
      await page.eval("(() => { const f = document.getElementById('field'); f.focus(); f.setSelectionRange(2, 7); })()");
      await openFromKeyboardContext(); // no pointer press, so the field keeps focus like a keyboard-opened menu
      await page.waitFor("document.querySelector('[role=menu]')");
      assert.equal(await page.eval("document.activeElement.id"), "field");
      assert.equal(await page.eval("(() => { const f = document.getElementById('field'); return f.selectionStart + ',' + f.selectionEnd; })()"), "2,7");
      assert.equal(await activeLabel(), "Copy");
      await page.press("ArrowDown");
      assert.equal(await activeLabel(), "Paste");
      await page.press("End");
      assert.equal(await activeLabel(), "Select all");
      await page.press("Home");
      assert.equal(await activeLabel(), "Copy");
      assert.notEqual(await attr("[role=menu]", "aria-activedescendant"), null);
      await page.press("Enter");
      await page.waitFor("!document.querySelector('[role=menu]')");
      has(await log(), "menu:copy");
      assert.equal(await page.eval("document.activeElement.id"), "field"); // focus restored to the opener
      await openFromKeyboardContext();
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=menu]')");
      assert.equal(await page.eval("document.activeElement.id"), "field");
    });

    it("autoFocus=false: Ctrl/Cmd chords pass through to the page (Cmd+C is not swallowed)", async () => {
      await open("demo=menu&autoFocus=0");
      await page.eval("(() => { window.__seen = []; window.addEventListener('keydown', (e) => window.__seen.push(e.key + ':' + e.defaultPrevented)); })()");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.press("c", ["meta"]);
      assert.deepEqual(await page.eval("window.__seen"), ["c:false"]);
      assert.equal(await count("[role=menu]"), 1);
    });

    it("autoFocus=false: Tab closes the menu like the focused menu does", async () => {
      await open("demo=menu&autoFocus=0");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.press("Tab");
      await page.waitFor("!document.querySelector('[role=menu]')");
    });

    it("initialHighlight=none: nothing highlighted; ArrowDown starts at the first row, ArrowUp at the last; Enter with none does nothing", async () => {
      await openMenu("highlight=none");
      assert.equal(await activeLabel(), null);
      assert.equal(await attr("[role=menu]", "aria-activedescendant"), null);
      await page.press("Enter");
      assert.equal(await count("[role=menu]"), 1);
      await page.press("ArrowDown");
      assert.equal(await activeLabel(), "Copy");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=menu]')");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.press("ArrowUp");
      assert.equal(await activeLabel(), "Select all");
    });

    it("autoFocus=false + initialHighlight=none + itemAs=button together stay keyboard operable", async () => {
      await open("demo=menu&autoFocus=0&highlight=none&itemAs=button");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.press("ArrowUp");
      assert.equal(await activeLabel(), "Select all");
      await page.press("Enter");
      await page.waitFor("!document.querySelector('[role=menu]')");
      has(await log(), "menu:all");
    });

    it("exitMs: the chosen action runs at once, the menu plays is-closing and unmounts after the delay; input during exit is ignored", async () => {
      await openMenu("exit=200&scrim=s");
      await page.press("Enter");
      const started = Date.now();
      has(await log(), "menu:copy"); // not delayed
      has(await log(), "menu:exit-start");
      assert.equal(await count("[role=menu].is-closing"), 1);
      assert.equal(await count(".rk-menu-scrim.is-closing"), 1);
      assert.equal(await page.eval("document.querySelector('[role=menu]').style.getPropertyValue('--rk-menu-exit-ms')"), "200ms");
      await page.press("Enter"); // ignored while exiting
      await page.click(".rk-menu-scrim"); // scrim is click-through while exiting, nothing happens
      await page.waitFor("!document.querySelector('[role=menu]')");
      assert.ok((Date.now() - started) >= (150), `expected ${Date.now() - started} >= ${150}`);
      const l = await log();
      assert.equal(l.split("menu:copy").length - 1, 1);
      assert.equal(l.split("menu:exit-start").length - 1, 1);
      assert.equal(l.split("menu:closed").length - 1, 1);
    });

    it("exitMs with exitClassName, Escape and scrim click", async () => {
      await openMenu("exit=120&exitClass=bye");
      await page.press("Escape");
      assert.equal(await count("[role=menu].bye"), 1);
      assert.equal(await count("[role=menu].is-closing"), 0);
      await page.waitFor("!document.querySelector('[role=menu]')");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.clickAt(5, 5);
      assert.equal(await count(".rk-menu-scrim.bye"), 1);
      await page.waitFor("!document.querySelector('[role=menu]')");
    });

    it("B1: a second right-click during an exit animation opens a new menu that the old exit does not close", async () => {
      await openMenu("exit=250");
      await page.press("Escape");
      await page.waitFor("document.querySelector('[role=menu].is-closing')");
      await page.click("#area", "right"); // lands on the page: the exiting scrim is click-through
      await page.quiet(500);
      assert.equal(await count("[role=menu]"), 1);
      assert.equal(await count("[role=menu].is-closing"), 0);
      assert.equal((await log()).split("menu:closed").length - 1, 0); // the old exit was cancelled; onClose never fired for the new menu
      await page.press("ArrowDown");
      assert.equal(await activeLabel(), "Paste");
      await page.press("Enter");
      await page.waitFor("!document.querySelector('[role=menu]')");
      has(await log(), "menu:paste");
    });

    it("B1 (useContextMenu): re-opening during the exit mounts a fresh menu that the old exit cannot close", async () => {
      await open("demo=hook");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      await page.press("Escape");
      await page.waitFor("document.querySelector('[role=menu].is-closing')");
      await page.click("#area", "right");
      await page.quiet(500);
      assert.equal(await count("[role=menu]"), 1);
      assert.equal(await count("[role=menu].is-closing"), 0);
      await page.press("Enter");
      has(await log(), "hook:alpha");
    });

    it("N1: a composing Space/Enter (IME) is neither prevented nor runs the highlighted item when autoFocus=false", async () => {
      await open("demo=menu&autoFocus=0");
      await page.click("#area", "right");
      await page.waitFor("document.querySelector('[role=menu]')");
      const prevented = await page.eval(`(() => {
        const out = [];
        for (const init of [{ key: 'Enter', isComposing: true }, { key: ' ', isComposing: true }, { key: 'Process', keyCode: 229 }]) {
          const e = new KeyboardEvent('keydown', { ...init, bubbles: true, cancelable: true });
          document.getElementById('field').dispatchEvent(e);
          out.push(e.defaultPrevented);
        }
        return out;
      })()`);
      assert.deepEqual(prevented, [false, false, false]);
      assert.equal(await count("[role=menu]"), 1);
      lacks(await log(), "menu:copy");
    });

    describe("keyboard=escape-only", () => {
      const eo = "keyboard=escape-only&itemAs=button&autoFocus=0";
      it("no highlight, items are tabbable buttons, Tab/Space/Enter are native, Escape closes", async () => {
        await open(`demo=menu&${eo}`);
        await page.eval("document.getElementById('page-btn').focus()");
        await page.eval("document.getElementById('area').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 120, clientY: 120 }))");
        await page.waitFor("document.querySelector('[role=menu]')");
        assert.equal(await count(".rk-menu__item.is-active"), 0);
        assert.equal(await attr("[role=menu]", "aria-activedescendant"), null);
        assert.equal(await count(".rk-menu__item[tabindex]"), 0);
        // Space on a focused page button outside the menu still activates it (nothing captured page-wide).
        await page.press(" ");
        has(await log(), "page:btn");
        assert.equal(await count("[role=menu]"), 1);
        // Tab walks into the item buttons (Cut is disabled and skipped natively).
        await page.eval("document.getElementById('field').focus()");
        const seen = [];
        for (let i = 0; i < 6 && seen.length < 3; i++) {
          await page.press("Tab");
          const t = await page.eval("document.activeElement.closest('.rk-menu__item') ? document.activeElement.textContent : ''");
          if (t) seen.push(t);
        }
        assert.deepEqual(seen.map((t) => t.replace(/^c/, "").replace(/(⌘|Ctrl)C$/, "")), ["Copy", "Paste", "Select all"]);
        assert.equal(await count("[role=menu]"), 1);
        // Enter on the focused item activates it exactly once.
        await page.press("Enter");
        await page.waitFor("!document.querySelector('[role=menu]')");
        assert.equal((await log()).split("menu:all").length - 1, 1);
      });

      it("Escape closes from the page, restores focus, and the listener is gone afterwards", async () => {
        await open(`demo=menu&${eo}`);
        await page.eval("document.getElementById('field').focus()");
        await page.eval("document.getElementById('area').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 120, clientY: 120 }))");
        await page.waitFor("document.querySelector('[role=menu]')");
        await page.press("Escape");
        await page.waitFor("!document.querySelector('[role=menu]')");
        assert.equal(await page.eval("document.activeElement.id"), "field");
        const prevented = await page.eval("(() => { const e = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }); document.getElementById('field').dispatchEvent(e); return e.defaultPrevented; })()");
        assert.equal(prevented, false);
      });

      it("IME guard applies to Escape; arrows and Enter on the page are not captured", async () => {
        await open(`demo=menu&${eo}`);
        await page.click("#area", "right");
        await page.waitFor("document.querySelector('[role=menu]')");
        const r = await page.eval(`(() => {
          const send = (init) => { const e = new KeyboardEvent('keydown', { ...init, bubbles: true, cancelable: true }); document.getElementById('field').dispatchEvent(e); return e.defaultPrevented; };
          return [send({ key: 'Escape', isComposing: true }), send({ key: 'ArrowDown' }), send({ key: 'Enter' }), send({ key: ' ' }), send({ key: 'Tab' })];
        })()`);
        assert.deepEqual(r, [false, false, false, false, false]);
        assert.equal(await count("[role=menu]"), 1);
      });
    });

    it("default (no exitMs): closes immediately, no exit class or variable", async () => {
      await openMenu("");
      await page.press("Escape");
      await page.waitFor("!document.querySelector('[role=menu]')", 300);
      lacks(await log(), "exit-start");
    });
  });

  describe("ModalShell and Dialog", () => {
    it("default dismisses on backdrop mousedown", async () => {
      await open("demo=modal");
      await page.eval("document.querySelector('.rk-overlay').dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))");
      await page.waitFor("document.getElementById('closed')");
    });

    it("dismissOn=click: mousedown alone does nothing; a press that starts inside and ends on the backdrop does not close; a full backdrop click does", async () => {
      await open("demo=modal&dismissOn=click");
      await page.eval("document.querySelector('.rk-overlay').dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))");
      await page.quiet(250);
      assert.equal(await count(".rk-modal"), 1);
      await page.eval("(() => { document.querySelector('.rk-modal').dispatchEvent(new MouseEvent('mousedown', { bubbles: true })); document.querySelector('.rk-overlay').dispatchEvent(new MouseEvent('click', { bubbles: true })); })()");
      await page.quiet(250);
      assert.equal(await count(".rk-modal"), 1);
      await page.clickAt(5, 5);
      await page.waitFor("document.getElementById('closed')");
    });

    it("dismissOn=click still closes on Escape and keeps the focus trap", async () => {
      await open("demo=modal&dismissOn=click");
      await page.press("Tab");
      assert.equal(await page.eval("!!document.activeElement.closest('.rk-modal')"), true);
      await page.press("Escape");
      await page.waitFor("document.getElementById('closed')");
    });

    it("overlayClassName and overlayStyle reach the backdrop", async () => {
      await open("demo=modal&overlayClass=my-overlay&overlayBg=rgb(1,2,3)");
      assert.equal(await count(".rk-overlay.my-overlay"), 1);
      assert.equal(await page.eval("getComputedStyle(document.querySelector('.rk-overlay')).backgroundColor"), "rgb(1, 2, 3)");
    });

    it("ariaLabel replaces aria-labelledby", async () => {
      await open("demo=modal&ariaLabel=Plain%20dialog");
      assert.equal(await attr(".rk-modal", "aria-label"), "Plain dialog");
      assert.equal(await attr(".rk-modal", "aria-labelledby"), null);
      await open("demo=modal");
      assert.equal(await attr(".rk-modal", "aria-label"), "Plain");
    });

    it("ActionDialog: three actions in order with variants and classes, explicit alertdialog, autoFocus action, trap, Escape", async () => {
      await open("demo=action&role=alertdialog");
      assert.equal(await count("[role=alertdialog]"), 1);
      assert.deepEqual(await page.eval("[...document.querySelectorAll('.rk-modal__actions .rk-btn')].map((b) => b.textContent)"), ["Don't save", "Cancel", "Save"]);
      assert.equal(await count(".rk-btn--danger.act-dont"), 1);
      assert.equal(await count(".rk-btn--primary.act-save"), 1);
      assert.equal(await page.eval("document.activeElement.textContent"), "Save");
      await page.press("Tab");
      assert.equal(await page.eval("document.activeElement.textContent"), "Don't save"); // wrapped, trapped
      await page.press("Tab");
      assert.equal(await page.eval("document.activeElement.textContent"), "Cancel");
      await page.click(".act-save");
      has(await log(), "action:save");
      await page.press("Escape");
      await page.waitFor("document.getElementById('closed')");
      has(await log(), "action:closed");
    });

    it("ActionDialog defaults to role=dialog and, with no autoFocus action, focuses the first control", async () => {
      await open("demo=action&focus=0");
      assert.equal(await count("[role=dialog]"), 1);
      assert.equal(await count("[role=alertdialog]"), 0);
      assert.equal(await page.eval("document.activeElement.textContent"), "Don't save");
    });
  });

  describe("CommandPalette", () => {
    it("inputAriaLabel is independent of the placeholder", async () => {
      await open("demo=palette&inputAria=Search%20files");
      assert.equal(await attr("input[role=combobox]", "aria-label"), "Search files");
      assert.equal(await attr("input[role=combobox]", "placeholder"), "Search or run a command…");
      await open("demo=palette");
      assert.equal(await attr("input[role=combobox]", "aria-label"), "Search or run a command…");
    });

    it("enterDelayMs delays running the command", async () => {
      await open("demo=palette&delay=400");
      await page.waitFor("document.activeElement === document.querySelector('input[role=combobox]')");
      await page.type("theme");
      await page.press("Enter");
      const t = Date.now();
      await page.waitFor("document.getElementById('log').textContent.includes('cmd:theme')");
      assert.ok((Date.now() - t) >= (300), `expected ${Date.now() - t} >= ${300}`);
      await open("demo=palette&delay=0");
      await page.waitFor("document.activeElement === document.querySelector('input[role=combobox]')");
      await page.type("theme");
      await page.press("Enter");
      await page.waitFor("document.getElementById('log').textContent.includes('cmd:theme')", 1000);
    });

    it("a second Enter during the exit animation does not run the command again (#94)", async () => {
      await open("demo=palette&delay=400");
      await page.waitFor("document.activeElement === document.querySelector('input[role=combobox]')");
      await page.type("theme");
      await page.press("Enter");
      await page.press("Enter");
      await page.waitFor("document.getElementById('closed') && document.getElementById('log').textContent.includes('cmd:theme')");
      await page.quiet(500); // a second run would follow the first within its own delay
      assert.equal(((await log()).match(/cmd:theme/g) ?? []).length, 1);
      assert.equal(await count("#closed"), 1);
    });

    it("rank replaces the built-in filtering; rankCommands is the built-in", async () => {
      await open("demo=palette&rank=only-theme");
      assert.deepEqual(await page.eval("[...document.querySelectorAll('[role=option]')].map((o) => o.dataset.command)"), ["theme"]);
      await open("demo=palette&rank=reverse");
      assert.deepEqual(await page.eval("[...document.querySelectorAll('[role=option]')].map((o) => o.dataset.command)"), ["theme", "save", "open"]); // reversed rank, then grouped by first-seen group
      await open("demo=palette");
      assert.deepEqual(await page.eval("[...document.querySelectorAll('[role=option]')].map((o) => o.dataset.command)"), ["open", "save", "theme"]);
    });

    it("searchIcon and renderIcon replace the icons; arrow selection still works", async () => {
      await open("demo=palette&searchIcon=1&renderIcon=1&iconClass=ic");
      assert.equal(await count("#my-search"), 1);
      assert.equal(await count(".rk-palette__field svg"), 0);
      assert.equal(await count(".rk-palette__icon.ic > u.my-icon"), 3);
      assert.equal(await attr(".my-icon", "data-active"), "true");
      await page.press("ArrowDown");
      assert.equal(await attr("[role=option][aria-selected=true]", "data-command"), "save");
      await open("demo=palette&searchIcon=none");
      assert.equal(await count(".rk-palette__field svg"), 0);
    });
  });

  describe("ToastViewport", () => {
    const push = (kind, msg = "Hello") => page.eval(`window.__bus.push(${JSON.stringify(msg)}, { kind: ${JSON.stringify(kind)}, ttl: 0 })`);

    it("roles per kind: ViewRight mapping (error alert, others no role); default unchanged", async () => {
      await open("demo=toast&roles=vr");
      await push("info");
      await push("error", "bad");
      await page.waitFor("document.querySelector('.rk-toast--error')");
      assert.equal(await attr(".rk-toast--info", "role"), null);
      assert.equal(await attr(".rk-toast--error", "role"), "alert");
      await open("demo=toast");
      await push("info");
      await page.waitFor("document.querySelector('.rk-toast--info')");
      assert.equal(await attr(".rk-toast--info", "role"), "status");
      await open("demo=toast&roles=log");
      await push("success");
      await push("error", "bad");
      await page.waitFor("document.querySelector('.rk-toast--error')");
      assert.equal(await attr(".rk-toast--success", "role"), "log");
      assert.equal(await attr(".rk-toast--error", "role"), "alert");
    });

    it("rowClassName (function) and exitClassName with exitMs", async () => {
      await open("demo=toast&rowClass=1&exitClass=bye&exit=500");
      await push("success");
      await page.waitFor("document.querySelector('.row-success')");
      assert.equal(await count(".rk-toast.row-success"), 1);
      await page.click(".rk-toast__x");
      assert.equal(await count(".rk-toast.is-leaving.bye.row-leaving"), 1);
      const t = Date.now();
      await page.waitFor("!document.querySelector('.rk-toast')", 3000);
      assert.ok((Date.now() - t) >= (300), `expected ${Date.now() - t} >= ${300}`);
    });

    it("renderGlyph replaces the glyph element; renderRow replaces the row and keeps role and classes", async () => {
      await open("demo=toast&glyph=1");
      await push("warning");
      await page.waitFor("document.querySelector('.rk-toast')");
      assert.equal(await count(".rk-toast__glyph"), 0);
      assert.equal(await count(".rk-toast > svg.my-glyph[data-kind=warning]"), 1);
      await open("demo=toast&row=1");
      await push("error", "custom row");
      await page.waitFor("document.querySelector('.my-row')");
      assert.equal(await attr(".my-row", "role"), "alert");
      assert.equal(await page.eval("document.querySelector('.my-row').classList.contains('rk-toast--error')"), true);
      await page.click(".my-row");
      await page.waitFor("!document.querySelector('.my-row')", 2000);
    });

    it("N3: changing exitMs while a toast is exiting does not strand it", async () => {
      await open("demo=toast&exit=600&rerender=1");
      await push("success");
      await page.waitFor("document.querySelector('.rk-toast')");
      await page.click(".rk-toast__x");
      await page.waitFor("document.querySelector('.rk-toast.is-leaving')");
      await page.eval("window.__setExit(50)");
      await page.waitFor("!document.querySelector('.rk-toast')", 3000);
    });

    it("--rk-toast-width sets the stack width; the default stays 26rem", async () => {
      await open("demo=toast");
      await push("info");
      await page.waitFor("document.querySelector('.rk-toast')");
      assert.equal(await page.eval("document.querySelector('[data-rk-toasts]').getBoundingClientRect().width"), 416);
      await page.eval("document.documentElement.style.setProperty('--rk-toast-width', '20rem')");
      assert.equal(await page.eval("document.querySelector('[data-rk-toasts]').getBoundingClientRect().width"), 320);
    });
  });
});
