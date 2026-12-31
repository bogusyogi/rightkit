import { beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { has, lacks, useBrowser, buildHarness } from "./browser.mjs";

const ctx = useBrowser((dir) => buildHarness(dir));
let page;

const log = () => page.eval("document.getElementById('log').textContent");
const open = async (query, w = 1100, h = 720) => {
  await page.setViewport(w, h);
  await page.goto(`${ctx.origin}/index.html?${query}`);
};
const exists = (sel) => page.eval(`!!document.querySelector(${JSON.stringify(sel)})`);
const focusedIn = (sel) => page.eval(`!!document.activeElement && !!document.activeElement.closest(${JSON.stringify(sel)})`);

describe("app-shell in real headless Chrome (muted)", { timeout: 60_000 }, () => {
  beforeEach(() => void (page = ctx.page));
  it("renders the fused default layout: titlebar over sidebar, 12px SVG joins on the active row, native-lights space on macOS", async () => {
    await open("p=macos&t=light");
    assert.equal(await page.eval("document.querySelector('.rk-item.is-active .rk-item__label').textContent"), "Video");
    assert.equal(await page.eval("document.querySelectorAll('.rk-item.is-active svg[data-rk-fuse]').length"), 2);
    assert.equal(await exists(".rk-top__lights"), true);
    assert.equal(await exists(".rk-caption"), false);
    // Fused: titlebar, sidebar and body share one chrome colour; the plane is a different surface.
    const colours = await page.eval(
      `(() => { const c = (s) => getComputedStyle(document.querySelector(s)).backgroundColor; return { top: c('.rk-top'), side: c('.rk-side'), plane: c('.rk-plane') }; })()`,
    );
    assert.equal(colours.top, colours.side);
    assert.notEqual(colours.plane, colours.side);
    // The active row meets the plane edge exactly (it is what the curves bridge).
    const edges = await page.eval(
      `(() => ({ row: document.querySelector('.rk-item.is-active').getBoundingClientRect().right, plane: document.querySelector('.rk-plane').getBoundingClientRect().left }))()`,
    );
    assert.ok((Math.abs(edges.row - edges.plane)) <= (1), `expected ${Math.abs(edges.row - edges.plane)} <= ${1}`);
    await open("p=windows&t=light");
    assert.equal(await exists(".rk-top__lights"), false);
    assert.equal(await exists(".rk-caption__close"), true);
  });

  it("keeps the window buttons clickable under any layer, follows the maximized state and reports a refused close", async () => {
    await open("p=windows&t=light&refuse=1");
    const count = async (line) => (await log()).split("\n").filter((l) => l === line).length;
    const closeHit = "(() => { const r = document.querySelector('.rk-caption__close').getBoundingClientRect(); return !!document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest('.rk-caption__close'); })()";
    const cover = (cls) => page.eval(`(() => { document.getElementById('cover')?.remove(); const d = document.createElement('div'); d.id = 'cover'; d.className = ${JSON.stringify(cls)}; d.style.cssText = 'position:fixed;inset:0;z-index:999'; document.body.append(d); })()`);
    await cover("");
    assert.equal(await page.eval(closeHit), false, "a plain layer covers the button");
    for (const cls of ["rk-clear-caption", "rk-overlay", "rk-menu-scrim"]) {
      await cover(cls);
      assert.equal(await page.eval(closeHit), true, cls);
      assert.equal(await page.eval("document.elementFromPoint(innerWidth / 2, 10).id"), "cover", `${cls} still covers the rest of the bar`);
    }
    await page.click(".rk-caption__close");
    assert.equal(await count("window:close"), 1);
    await page.waitFor("document.getElementById('log').textContent.includes('refused:close:refused by host')");
    assert.equal(await exists("[data-rk-restore]"), false);
    await page.click(".rk-caption__btn:nth-child(2)");
    await page.waitFor("!!document.querySelector('[data-rk-restore]')");
    await page.click(".rk-caption__btn:nth-child(2)");
    await page.waitFor("!document.querySelector('[data-rk-restore]')");
  });

  it("navigates by click and arrow keys, and keeps one roving tab stop", async () => {
    await open("p=macos&t=light");
    await page.click("[data-nav-id=jobs]");
    has(await log(), "nav:jobs");
    assert.equal(await page.eval("document.querySelector('.rk-top__title').textContent"), "Jobs");
    await page.eval("document.querySelector('[data-nav-id=jobs]').focus()");
    await page.press("ArrowDown");
    assert.equal(await page.eval("document.activeElement.dataset.navId"), "gallery");
    await page.press("Home");
    assert.equal(await page.eval("document.activeElement.dataset.navId"), "home");
    assert.equal(await page.eval("document.querySelectorAll('.rk-item[tabindex=\"0\"]').length"), 1);
  });

  it("opens the command palette with Cmd+K, filters, runs a command with Enter, and restores focus", async () => {
    await open("p=macos&t=light");
    await page.eval("document.querySelector('[data-nav-id=home]').focus()");
    await page.waitFor("window.__rkReady === true");
    await page.press("k", ["meta"]);
    await page.waitFor("document.activeElement === document.querySelector('input[role=combobox]')");
    assert.equal(await page.eval("document.activeElement.getAttribute('role')"), "combobox");
    await page.type("greet");
    await page.waitFor("document.querySelectorAll('[role=option]').length === 1");
    assert.equal(await page.eval("document.querySelector('[role=option]').dataset.command"), "app.hello");
    assert.equal(await page.eval("document.querySelector('.rk-palette__group').textContent"), "App");
    await page.press("Enter");
    await page.waitFor("!document.querySelector('.rk-palette')");
    await page.waitFor("document.getElementById('ran').dataset.count === '1'");
    has(await log(), "command:hello");
    // Nav destinations are palette commands too (default layout registers them).
    await page.press("k", ["meta"]);
    await page.waitFor("document.querySelector('.rk-palette')");
    await page.waitFor("document.activeElement === document.querySelector('input[role=combobox]')");
    await page.type("movie");
    await page.waitFor("document.querySelectorAll('[role=option]').length === 1");
    assert.equal(await page.eval("document.querySelector('[role=option]').dataset.command"), "nav:video");
    await page.press("Escape");
    await page.waitFor("!document.querySelector('.rk-palette')");
    assert.equal(await focusedIn(".rk-side"), true);
  });

  it("dispatches registry shortcuts: mod chords, sequences, bare keys only outside fields, and the help overlay lists them live", async () => {
    await open("p=macos&t=light");
    await page.waitFor("window.__rkReady === true");
    await page.press("s", ["meta"]);
    has(await log(), "shortcut:save");
    await page.press("g");
    await page.press("i");
    has(await log(), "shortcut:goto-inbox");
    await page.press("x");
    has(await log(), "shortcut:bare");
    const before = (await log()).split("shortcut:bare").length;
    await page.click("#typing");
    await page.press("x");
    await page.press("s", ["meta"]); // chords with a modifier still fire inside fields
    assert.equal((await log()).split("shortcut:bare").length, before);
    assert.equal(((await log()).match(/shortcut:save/g)).length, 2);
    await page.eval("document.activeElement.blur()");
    await page.press("?");
    await page.waitFor("document.querySelector('.rk-help')");
    const rows = await page.eval(
      "Object.fromEntries([...document.querySelectorAll('[data-shortcut]')].map((li) => [li.dataset.shortcut, li.querySelector('.rk-help__keys').textContent]))",
    );
    assert.equal(rows["app.save"], "⌘S");
    has(rows["app.goto-inbox"], "then");
    assert.equal(rows["shell.palette"], "⌘K");
    await page.press("Escape");
    await page.waitFor("!document.querySelector('.rk-help')");
  });

  it("uses Ctrl for `mod` on Windows", async () => {
    await open("p=windows&t=light");
    await page.press("s", ["meta"]);
    lacks(await log(), "shortcut:save");
    await page.press("s", ["ctrl"]);
    has(await log(), "shortcut:save");
    await page.press("k", ["ctrl"]);
    await page.waitFor("document.querySelector('.rk-palette')");
    assert.equal(await page.eval("document.querySelector('.rk-search__text, .rk-palette') ? 'ok' : ''"), "ok");
    await page.press("Escape");
  });

  it("shows toasts as an aria-live stack: success/error roles, action, auto-dismiss, manual dismiss", async () => {
    await open("p=macos&t=light");
    await page.click("#b-ok");
    await page.waitFor("document.querySelector('.rk-toast--success')");
    await page.click("#b-err");
    await page.waitFor("document.querySelector('.rk-toast--error')");
    assert.equal(await page.eval("document.querySelector('.rk-toast--error').getAttribute('role')"), "alert");
    assert.equal(await page.eval("document.querySelector('[data-rk-toasts]').getAttribute('aria-live')"), "polite");
    await page.click(".rk-toast--error .rk-toast__action");
    has(await log(), "toast:retry");
    await page.waitFor("!document.querySelector('.rk-toast--error')");
    await page.click(".rk-toast--success .rk-toast__x");
    await page.waitFor("!document.querySelector('.rk-toast--success')");
    await page.click("#b-short");
    await page.waitFor("document.querySelector('.rk-toast--info')");
    await page.waitFor("!document.querySelector('.rk-toast--info')", 3000); // ttl 400ms
  });

  it("confirm dialog: focus trap cycles, Escape resolves false, danger starts on Cancel, Delete resolves true, focus restored", async () => {
    await open("p=macos&t=light");
    await page.click("#b-confirm");
    await page.waitFor("document.querySelector('[role=alertdialog]')");
    assert.equal(await page.eval("document.activeElement.textContent"), "Cancel");
    await page.press("Tab");
    assert.equal(await page.eval("document.activeElement.textContent"), "Delete");
    await page.press("Tab");
    assert.equal(await page.eval("document.activeElement.textContent"), "Cancel"); // wrapped, never reached the page behind
    await page.press("Escape");
    await page.waitFor("!document.querySelector('[role=alertdialog]')");
    has(await log(), "confirm:false");
    assert.equal(await page.eval("document.activeElement.id"), "b-confirm");
    await page.click("#b-confirm");
    await page.waitFor("document.querySelector('[role=alertdialog]')");
    await page.click("[role=alertdialog] .rk-btn--danger");
    await page.waitFor("!document.querySelector('[role=alertdialog]')");
    has(await log(), "confirm:true");
  });

  it("prompt dialog validates and resolves the typed value", async () => {
    await open("p=macos&t=light");
    await page.click("#b-prompt");
    await page.waitFor("document.querySelector('[role=dialog] input')");
    assert.equal(await page.eval("document.activeElement.value"), "Untitled"); // autofocused
    await page.eval("document.querySelector('[role=dialog] input').select()");
    await page.type("   "); // replace the selection with blanks
    await page.press("Enter");
    await page.waitFor("document.querySelector('.rk-modal__error')");
    assert.equal(await page.eval("document.querySelector('.rk-modal__error').textContent"), "Name required");
    await page.eval("document.querySelector('[role=dialog] input').select()");
    await page.type("Final cut");
    await page.press("Enter");
    await page.waitFor("!document.querySelector('[role=dialog]')");
    has(await log(), "prompt:Final cut");
  });

  it("app-owned context menu: opens at the pointer inside the viewport, arrows + Enter run the item, disabled is skipped, Escape closes", async () => {
    await open("p=macos&t=light");
    await page.click("#row-a", "right");
    await page.waitFor("document.querySelector('[role=menu]')");
    const labels = await page.eval("[...document.querySelectorAll('[role^=menuitem]')].map((e) => e.textContent.replace(/\\s+/g, ' ').trim())");
    assert.equal(labels[0], "Open alpha.mp4");
    has(labels, "Delete");
    assert.equal(await page.eval("document.querySelector('[role=menuitemcheckbox]').getAttribute('aria-checked')"), "true");
    const box = await page.rect("[role=menu]");
    assert.ok((box.x + box.width) <= (1100), `expected ${box.x + box.width} <= ${1100}`);
    assert.ok((box.y + box.height) <= (720), `expected ${box.y + box.height} <= ${720}`);
    await page.press("ArrowDown");
    await page.press("ArrowDown");
    await page.press("ArrowDown"); // Pinned -> Delete (Unavailable is disabled)
    await page.press("ArrowDown"); // wraps to Open
    await page.press("End");
    await page.press("Enter");
    await page.waitFor("!document.querySelector('[role=menu]')");
    has(await log(), "menu:delete");
    await page.click("#row-a", "right");
    await page.waitFor("document.querySelector('[role=menu]')");
    await page.press("Escape");
    await page.waitFor("!document.querySelector('[role=menu]')");
    await page.click("#row-a", "right");
    await page.waitFor("document.querySelector('[role=menu]')");
    await page.clickAt(5, 400);
    await page.waitFor("!document.querySelector('[role=menu]')");
  });

  it("theme: appearance menu switches data-theme and the plane token changes; dark follows the OS when set to system", async () => {
    await open("p=macos");
    const plane = () => page.eval("getComputedStyle(document.querySelector('.rk-plane')).backgroundColor");
    await page.setColorScheme("light");
    // The store follows OS changes from its own listener; wait for it before sampling.
    await page.waitFor("document.documentElement.dataset.theme === 'light'");
    const light = await plane();
    await page.click("[aria-label=Appearance]");
    await page.waitFor("document.querySelector('[role=menu]')");
    await page.eval("[...document.querySelectorAll('[role^=menuitem]')].find((e) => e.textContent.includes('Dark')).click()");
    await page.waitFor("document.documentElement.dataset.theme === 'dark'");
    const dark = await plane();
    assert.notEqual(dark, light);
    await page.click("[aria-label=Appearance]");
    await page.waitFor("document.querySelector('[role=menu]')");
    has(await page.eval("document.querySelector('[role=menuitemcheckbox][aria-checked=true]').textContent"), "Dark");
    await page.eval("[...document.querySelectorAll('[role^=menuitem]')].find((e) => e.textContent.includes('System')).click()");
    // System keeps data-theme set to the resolved value (light while the OS is light).
    await page.waitFor("document.documentElement.dataset.theme === 'light'");
    await page.setColorScheme("dark");
    await page.waitFor("document.documentElement.dataset.theme === 'dark'");
    assert.equal(await plane(), dark);
    await page.setColorScheme("light");
  });

  it("collapses the sidebar from the titlebar toggle and Cmd+\\, and goes to an overlay on narrow windows", async () => {
    await open("p=macos&t=light");
    assert.equal(await page.eval("!document.querySelector('.rk-side').hidden"), true);
    await page.click("[aria-label='Toggle sidebar']");
    await page.waitFor("document.querySelector('.rk-side').hidden");
    await page.press("\\", ["meta"]);
    await page.waitFor("!document.querySelector('.rk-side').hidden");
    await open("p=macos&t=light", 600, 700);
    assert.equal(await page.eval("getComputedStyle(document.querySelector('.rk-side')).position"), "absolute");
  });

  it("custom layout (MailRight-style, no AppShell): shared palette, shortcuts, toast and menu still work around app-owned chrome", async () => {
    await open("layout=custom&p=windows&t=light");
    assert.equal(await exists(".rk-side"), false);
    assert.equal(await exists(".rk-caption__close"), true);
    assert.equal(await page.eval("document.getElementById('custom-bar').textContent"), "3 unread");
    await page.press("k", ["ctrl"]);
    await page.waitFor("document.querySelector('.rk-palette')");
    await page.type("hello");
    await page.press("Enter");
    await page.waitFor("document.getElementById('ran').dataset.count === '1'");
    await page.press("s", ["ctrl"]);
    has(await log(), "shortcut:save");
    await page.click("#b-ok");
    await page.waitFor("document.querySelector('.rk-toast--success')");
    await page.click("#mail-W", "right");
    await page.waitFor("document.querySelector('[role=menu]')");
    await page.press("Enter");
    has(await log(), "menu:archive");
  });

});
