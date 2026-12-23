// Cascade behaviour of the shipped stylesheets in real headless Chrome: the layered entry loses to host
// utilities and unlayered host CSS, renders identically to shell.css when the host adds nothing, and
// the structure file works on its own. Pages are static; no framework involved.
import { beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { useBrowser, pkgRoot } from "./browser.mjs";

let browserPage;

const FIXTURE = `
<div id="fx">
  <div class="rk-shell rk-shell--fused" style="height:300px"><header class="rk-top"><div class="rk-top__side"><span class="rk-top__lights"></span></div><div class="rk-top__title">T</div><div class="rk-top__drag"></div></header>
    <div class="rk-body"><aside class="rk-side"><nav class="rk-nav"><div class="rk-group"><h6>G</h6><button class="rk-item is-active"><span class="rk-item__label">One</span></button><button class="rk-item"><span class="rk-item__label">Two</span></button></div></nav></aside><main class="rk-plane"><div class="rk-page"><div class="rk-page__scroll">
      <button id="primary" class="rk-btn rk-btn--primary bg-hot">Go</button><button id="secondary" class="rk-btn rk-btn--secondary">Cancel</button><button class="rk-btn rk-btn--danger rk-btn--sm">Del</button>
      <input class="rk-input" value="x"><div class="rk-card">Card</div><span class="rk-badge rk-badge--ok">ok</span><div class="rk-seg"><button class="rk-seg__item is-on">A</button></div>
      <button class="rk-toggle" role="switch" aria-checked="true"><span class="rk-toggle__knob"></span></button>
    </div></div></main></div></div>
  <div class="rk-overlay rk-overlay--center"><div class="rk-modal" style="width:300px"><h2 class="rk-modal__title">Title</h2><p class="rk-modal__desc">d</p><div class="rk-modal__actions"><button id="inmodal" class="font-big">Plain</button><button id="inmodal2">Inherit</button></div></div></div>
  <div class="rk-menu" style="left:20px;top:20px;width:200px"><div class="rk-menu__item is-active"><span class="rk-menu__lead">✓</span><span class="rk-menu__label">Copy</span></div><div class="rk-menu__sep"></div><div class="rk-menu__item is-disabled"><span class="rk-menu__label">Cut</span></div></div>
  <div class="rk-toasts" data-rk-toasts><div class="rk-toast rk-toast--error"><span class="rk-toast__glyph">!</span><span class="rk-toast__msg">m</span><button class="rk-toast__x">x</button></div></div>
</div>`;

const HASH = `(() => {
  const hash = (s) => { let h = 2166136261; for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); } return (h >>> 0).toString(16); };
  const out = {};
  const walk = (el, path) => {
    const cs = getComputedStyle(el);
    const props = [];
    for (let i = 0; i < cs.length; i++) { const p = cs[i]; if (p === 'transition' || p.startsWith('animation')) continue; props.push(p + ':' + cs.getPropertyValue(p)); }
    const r = el.getBoundingClientRect();
    const key = path + '/' + el.tagName.toLowerCase() + '.' + (el.getAttribute('class') || '');
    out[key] = hash(props.sort().join(';') + [r.x, r.y, r.width, r.height].map((n) => Math.round(n * 10) / 10).join(','));
    let i = 0;
    for (const c of el.children) walk(c, key + '[' + (i++) + ']');
  };
  walk(document.getElementById('fx'), '');
  return out;
})()`;

const ORDER = "<style>@layer theme, base, rk, components, utilities;</style>";
const HOST = `<style>
@layer base { button { background-color: rgb(250, 0, 0); } }
@layer utilities { .bg-hot { background-color: rgb(1, 2, 3); } .font-big { font-size: 31px; } }
</style>`;
const page = (head) => `<!doctype html><html><head><meta charset="utf-8">${head}</head><body style="margin:0">${FIXTURE}<script>window.__ready = true;</script></body></html>`;

const PAGES = {
  "unlayered.html": page('<link rel="stylesheet" href="shell.css">'),
  "plain-layered.html": page(`${ORDER}<link rel="stylesheet" href="shell.layered.css">`),
  "unlayered-host.html": page(`<link rel="stylesheet" href="shell.css">${HOST}`),
  "layered-host.html": page(`${ORDER}<link rel="stylesheet" href="shell.layered.css">${HOST}`),
  "layered-unlayered-host.html": page(`${ORDER}<link rel="stylesheet" href="shell.layered.css">${HOST}<style>.rk-btn--primary { background-color: rgb(9, 9, 9); }</style>`),
  "layered-no-order.html": page(`<link rel="stylesheet" href="shell.layered.css">${HOST}`),
  "halves.html": page('<link rel="stylesheet" href="shell.structure.css"><link rel="stylesheet" href="shell.visual.css">'),
  "structure-only.html": page('<link rel="stylesheet" href="shell.structure.css">'),
};

// After PAGES: the hook runs as soon as it is registered.
const ctx = useBrowser((dir) => {
  for (const f of ["shell.css", "shell.layered.css", "shell.structure.css", "shell.visual.css"]) copyFileSync(join(pkgRoot, f), join(dir, f));
  for (const [name, html] of Object.entries(PAGES)) writeFileSync(join(dir, name), html);
  writeFileSync(join(dir, "index.html"), "<!doctype html>"); // the server's fallback (favicon requests)
});

const go = async (name) => {
  await browserPage.setViewport(1100, 720);
  await browserPage.setColorScheme("light");
  await browserPage.goto(`${ctx.origin}/${name}`);
  await browserPage.moveTo(1, 719);
  await browserPage.waitFor("document.getAnimations().length === 0"); // entrance animations done, styles comparable
};
const css = (selector, prop) => browserPage.eval(`getComputedStyle(document.querySelector(${JSON.stringify(selector)})).${prop}`);

describe("stylesheet cascade in real headless Chrome", { timeout: 60_000 }, () => {
  beforeEach(() => void (browserPage = ctx.page));
  it("0.6.5: after a data-theme switch every text element follows the ink directly, not only the root (WKWebView stale inherited colour)", async () => {
    // Real Chrome cannot reproduce the WebKit invalidation bug; this pins the outcome (computed ink, light then dark then light)
    // and, through the css.test.ts rule, that each element declares `color: var(--rk-ink)` itself.
    await go("unlayered.html");
    const els = [".rk-top__title", ".rk-top", ".rk-side", ".rk-plane", ".rk-item__label", ".rk-modal__title", ".rk-toast__msg"];
    const inks = () => Promise.all(els.map((s) => css(s, "color")));
    const LIGHT = "rgb(35, 31, 26)";
    const DARK = "rgb(242, 240, 236)";
    assert.deepEqual(await inks(), els.map(() => LIGHT));
    await browserPage.eval(`document.documentElement.setAttribute("data-theme", "dark")`);
    assert.deepEqual(await inks(), els.map(() => DARK));
    await browserPage.eval(`document.documentElement.setAttribute("data-theme", "light")`);
    assert.deepEqual(await inks(), els.map(() => LIGHT));
  });

  it("shell.layered.css: a host utility in @layer utilities overrides a layered rk rule and the button font reset (G1, G2)", async () => {
    await go("layered-host.html");
    assert.equal(await css("#primary", "backgroundColor"), "rgb(1, 2, 3)");
    assert.equal(await css("#inmodal", "fontSize"), "31px");
    assert.equal(await css("#inmodal2", "fontSize"), "13px"); // untouched buttons still inherit
  });

  it("with the documented order line, a lower base layer (preflight-style button reset) does not beat rk", async () => {
    await go("layered-host.html");
    assert.notEqual(await css("#secondary", "backgroundColor"), "rgb(250, 0, 0)");
    assert.match(await css("#secondary", "backgroundColor"), /^rgba\(35, 31, 26, 0\.08/); // --rk-fill-2
  });

  it("without the order line rk is declared before base, so base wins: the order line is required", async () => {
    await go("layered-no-order.html");
    assert.equal(await css("#secondary", "backgroundColor"), "rgb(250, 0, 0)");
  });

  it("unlayered host CSS beats any rk rule regardless of specificity or source order", async () => {
    await go("layered-unlayered-host.html");
    assert.equal(await css("#primary", "backgroundColor"), "rgb(9, 9, 9)");
  });

  it("with no host CSS the layered entry renders identically to shell.css (computed style and box of every element)", async () => {
    await go("unlayered.html");
    const unlayered = await browserPage.eval(HASH);
    await go("plain-layered.html");
    const layered = await browserPage.eval(HASH);
    assert.ok((Object.keys(unlayered).length) > (40), `expected ${Object.keys(unlayered).length} > ${40}`);
    assert.deepEqual(Object.keys(layered).filter((k) => layered[k] !== unlayered[k]), []);
  });

  it("structure + visual loaded as two files equal shell.css", async () => {
    await go("unlayered.html");
    const whole = await browserPage.eval(HASH);
    await go("halves.html");
    const halves = await browserPage.eval(HASH);
    assert.deepEqual(Object.keys(halves).filter((k) => halves[k] !== whole[k]), []);
  });

  it("structure alone keeps overlays, menu and toasts functional and adds no decoration", async () => {
    await go("structure-only.html");
    assert.equal(await css(".rk-overlay", "position"), "fixed");
    assert.equal(await css(".rk-overlay", "zIndex"), "70");
    assert.equal(await css(".rk-overlay--center", "alignItems"), "center");
    assert.equal(await css(".rk-menu", "position"), "fixed");
    assert.equal(await css(".rk-menu", "zIndex"), "81");
    assert.equal(await css(".rk-toasts", "position"), "fixed");
    assert.equal(await css(".rk-toast", "pointerEvents"), "auto");
    assert.equal(await css(".rk-body", "display"), "flex");
    assert.equal(await css(".rk-menu", "backgroundColor"), "rgba(0, 0, 0, 0)");
    assert.equal(await css("#primary", "borderRadius"), "0px");
    assert.equal(await css(".rk-modal", "boxShadow"), "none");
  });
});
