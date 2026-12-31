// The stylesheet split: shell.css is structure + visual, and the layered entry wraps the same two files.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { combined } from "../scripts/build-shell-css.mjs";

const read = (name) => readFileSync(new URL(`../${name}`, import.meta.url), "utf8").replace(/\r\n?/g, "\n");
const bare = (css) => css.replace(/\/\*[\s\S]*?\*\//g, "");

/** Every declaration as "context | selector | property: value", comments and whitespace ignored. */
function declarations(css, context = "") {
  const out = [];
  const text = bare(css);
  let i = 0;
  while (i < text.length) {
    const open = text.indexOf("{", i);
    if (open === -1) break;
    const head = text.slice(i, open).trim();
    let depth = 1;
    let k = open + 1;
    while (k < text.length && depth) {
      if (text[k] === "{") depth++;
      else if (text[k] === "}") depth--;
      k++;
    }
    const body = text.slice(open + 1, k - 1);
    i = k;
    if (head.startsWith("@media")) out.push(...declarations(body, `${context}${head} `));
    else if (head.startsWith("@keyframes")) out.push(`${context}${head} | ${body.replace(/\s+/g, " ").trim()}`);
    else {
      let cur = "";
      let paren = 0;
      const flush = () => {
        if (cur.trim()) out.push(`${context}| ${head.replace(/\s+/g, " ")} | ${cur.trim().replace(/\s+/g, " ")}`);
        cur = "";
      };
      for (const ch of body) {
        if (ch === "(") paren++;
        if (ch === ")") paren--;
        if (ch === ";" && paren === 0) flush();
        else cur += ch;
      }
      flush();
    }
  }
  return out;
}

const structure = () => declarations(read("shell.structure.css"));
const visual = () => declarations(read("shell.visual.css"));
const onlyVisual = (rule) => {
  assert.ok(visual().includes(rule), rule);
  assert.equal(structure().includes(rule), false, rule);
};

test("shell.css is generated from the two halves and is not stale", () => {
  assert.equal(read("shell.css"), combined().replace(/\r\n?/g, "\n"));
});

test("shell.css is unlayered and self-contained", () => {
  assert.equal(/@layer|@import/.test(bare(read("shell.css"))), false);
});

test("shell.layered.css imports both halves into the rk layer and nothing else", () => {
  assert.deepEqual(bare(read("shell.layered.css")).trim().split("\n").map((l) => l.trim()), [
    '@import "./shell.structure.css" layer(rk);',
    '@import "./shell.visual.css" layer(rk);',
  ]);
});

test("the package exports and ships every stylesheet", () => {
  const pkg = JSON.parse(read("package.json"));
  for (const name of ["shell.css", "shell.layered.css", "shell.structure.css", "shell.visual.css", "suite-aliases.css"]) {
    assert.equal(pkg.exports[`./${name}`], `./${name}`);
    assert.ok(pkg.files.includes(name), name);
  }
});

test("shell text elements set their ink directly, so a data-theme switch restyles them (WKWebView stale colour)", () => {
  onlyVisual("| :where(.rk-top, .rk-top__title, .rk-side, .rk-plane, .rk-nav, .rk-item__label, .rk-brand-foot, .rk-page__band, .rk-page__scroll, .rk-page__head h1, .rk-field label, .rk-modal__title, .rk-modal__label, .rk-palette__label, .rk-toast__msg) | color: var(--rk-ink)");
});

test("rules that restyle a host's surface are visual, so a structure-only host is left alone", () => {
  for (const rule of [
    "| .rk-btn | display: inline-flex",
    "| .rk-btn:disabled | pointer-events: none",
    "| .rk-modal | overflow: auto",
    "| .rk-palette | overflow: hidden",
    "| :where(.rk-overlay, .rk-menu, .rk-toasts) button | font: inherit",
  ]) onlyVisual(rule);
});

test("the toast stack centres with `translate`, never `transform`, so a host translate utility does not stack with it", () => {
  for (const file of ["shell.structure.css", "shell.css"]) {
    const toasts = declarations(read(file)).filter((d) => d.includes("| .rk-toasts |"));
    assert.ok(toasts.includes("| .rk-toasts | translate: var(--rk-toast-translate, -50% 0)"), file);
    assert.equal(toasts.some((d) => /\| transform:/.test(d)), false, file);
  }
});

test("reduced motion is honoured by default and opted out only through data-rk-motion=full", () => {
  const reduced = declarations(read("shell.css")).filter((d) => d.startsWith("@media (prefers-reduced-motion: reduce)"));
  for (const name of ["modal", "palette", "menu", "toast", "overlay", "skeleton", "progress__fill"]) {
    const selector = `.rk-${name}:where(:not([data-rk-motion="full"], [data-rk-motion="full"] *))`;
    assert.ok(reduced.some((d) => d.includes(selector)), name);
  }
});

test("titlebar tokens fall back to the built-in values and are not frozen on :root", () => {
  const all = declarations(read("shell.css"));
  for (const rule of [
    "| .rk-top | background: var(--rk-top-bg, var(--rk-chrome))",
    "| .rk-top | border-bottom: var(--rk-top-border, none)",
    "| .rk-top__end | gap: var(--rk-top-end-gap, var(--rk-titlebar-gap))",
    "| .rk-caption | margin-right: var(--rk-caption-margin-end, calc(-1 * var(--rk-titlebar-pad-end)))",
    "| .rk-caption | margin-left: var(--rk-caption-margin-start, 6px)",
    "| .rk-caption__btn | cursor: var(--rk-caption-cursor, default)",
    "| .rk-caption__btn:hover | background: var(--rk-caption-hover-bg, var(--rk-fill-2))",
    "| .rk-caption__btn:focus-visible | outline: var(--rk-caption-outline, var(--rk-focus-width, 1px) solid var(--rk-focus))",
    "| .rk-caption__btn:focus-visible | outline-offset: var(--rk-caption-outline-offset, -1px)",
  ]) assert.ok(all.includes(rule), rule);
  const root = all.filter((d) => d.startsWith("| :root |"));
  for (const token of ["--rk-top-bg", "--rk-caption-hover-bg", "--rk-caption-margin-start", "--rk-caption-margin-end", "--rk-top-end-gap"]) {
    assert.equal(root.some((d) => d.includes(`| ${token}:`)), false, token);
  }
});

test("overlays and menu scrims leave out the corner of the window buttons", () => {
  const rule = declarations(read("shell.structure.css")).filter((d) => /:root:has\(\.rk-caption\).*clip-path: polygon/.test(d));
  assert.equal(rule.length, 1);
  assert.match(rule[0], /\.rk-overlay/);
  assert.match(rule[0], /\.rk-menu-scrim/);
  assert.match(rule[0], /\.rk-clear-caption/);
});

// The ring had 27 widths of its own, all 2px; there is one lighter ring now.
test("every focus ring takes the one shared width and the theme's colour", () => {
  const rings = declarations(read("shell.css")).filter((d) => d.includes("var(--rk-focus)") && !d.includes("| --rk-focus:"));
  assert.ok(rings.length > 25, `found ${rings.length} rings`);
  for (const ring of rings) assert.match(ring, /var\(--rk-focus-width, 1px\)/, ring);
  assert.ok(declarations(read("shell.css")).includes("| :root | --rk-focus-width: 1px"));
});

// One title bar height in every app, 40px (31 December 2026).
test("the title bar is 40px in every layout", () => {
  const heights = declarations(read("shell.css")).filter((d) => d.includes("| --rk-titlebar-height:"));
  assert.deepEqual(heights, ["| :root | --rk-titlebar-height: 40px"]);
});
