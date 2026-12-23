import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { LegalGate } from "../dist/LegalGate.js";

// Static markup only: the clicks, the async agree states and the injected styles need a DOM and are not covered here.

const TRUST_LINE = "HeardRight transcribes and listens for its wake word on your device.";
const theme = {
  bg: "#F7F3EC",
  surface: "#FFFFFF",
  border: "#E4DCDA",
  text: "#272322",
  muted: "#686160",
  accent: "#FF5630",
  accentContrast: "#FFFFFF",
  fontDisplay: "Tanker, sans-serif",
  fontBody: "sans-serif",
};

const props = (overrides = {}) => ({
  theme,
  appName: "HeardRight",
  trustLine: TRUST_LINE,
  documents: [{ title: "License", url: "https://heardright.app/legal/license/" }],
  agreementStatement: "I have read and agree to the HeardRight License.",
  variant: "first-run",
  onAgree: () => {},
  onQuit: () => {},
  ...overrides,
});

const page = (overrides) => renderToStaticMarkup(createElement(LegalGate, props(overrides)));
const rootStyle = (html) => /class="rk-legal-gate" style="([^"]*)"/.exec(html)[1];
const escapeRe = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

test("the window layout fills the viewport, and a contained host sizes it itself", () => {
  assert.ok(rootStyle(page()).includes("min-height:100vh"));
  assert.ok(!rootStyle(page({ layout: "contained" })).includes("min-height"));
});

test("a bundled document opens in place, not in a new window", () => {
  const html = page({ documents: [{ title: "License", onOpen: () => {} }] });
  assert.ok(html.includes('href="#"'));
  assert.ok(!html.includes("target="));
});

test("the gate forces no theme and sets no background or text colour unless the host passes one", () => {
  const bare = page({ theme: undefined });
  assert.ok(!bare.includes("data-theme"));
  assert.ok(!bare.includes("color-scheme"));
  assert.ok(!/(^|;)background:/.test(rootStyle(bare)));
  assert.ok(!/(^|;)color:/.test(rootStyle(bare)));

  const themed = rootStyle(page());
  assert.ok(themed.includes("background:#F7F3EC"));
  assert.ok(themed.includes("color:#272322"));
});

test("host CSS variable references pass through as the background and text colour", () => {
  const style = rootStyle(page({ theme: { bg: "var(--app-bg)", text: "var(--app-fg)" } }));
  assert.ok(style.includes("background:var(--app-bg)"));
  assert.ok(style.includes("color:var(--app-fg)"));
});

test("per-field eligibility overrides keep the other defaults, and an empty description is left out", () => {
  const html = page({
    eligibilityLabels: { legend: "Licensee", individual: { label: "Solo" }, enterprise: { description: "Via order form." } },
  });
  assert.ok(html.includes(">Licensee</legend>"));
  assert.ok(html.includes(">Solo<br/>"));
  assert.ok(html.includes("One person, my own devices, including my own freelance work."));
  assert.ok(html.includes("For an organization"));
  assert.ok(html.includes("Via order form."));

  const bare = page({ eligibilityLabels: { individual: { label: "Solo", description: "" } } });
  assert.ok(bare.includes(">Solo</span>"));
  assert.ok(!bare.includes("One person, my own devices"));
});

test("the eligibility legend is screen-reader only unless legendVisible is set", () => {
  assert.ok(page().includes('<legend class="rk-sr-only">Who is this license for</legend>'));
  const visible = page({ eligibilityLabels: { legendVisible: true } });
  assert.ok(visible.includes('<legend class="rk-legal-gate__legend"'));
  assert.ok(visible.includes(">Who is this license for</legend>"));
});

test("a host lockup replaces the publisher lockup, and null leaves the lockup empty", () => {
  const slot = page({ lockup: createElement("span", { "data-testid": "mine" }, "Acme") });
  assert.ok(slot.includes('<span data-testid="mine">Acme</span>'));
  assert.ok(!slot.includes("Orthic Labs</div>"));

  const empty = page({ lockup: null });
  assert.ok(/class="rk-legal-gate__lockup" style="[^"]*"><\/div>/.test(empty));
});

test("Agree starts disabled, with no basis chosen and the checkbox unticked", () => {
  const html = page();
  assert.ok(/rk-legal-gate__agree"[^>]*disabled=""/.test(html));
  assert.ok(!/type="radio"[^>]*checked/.test(html));
  assert.ok(!/type="checkbox"[^>]*checked/.test(html));
});

test("the re-acceptance variant says the terms changed, and first-run does not", () => {
  assert.ok(page({ variant: "re-acceptance" }).includes("The terms below have changed."));
  assert.ok(!page({ variant: "first-run" }).includes("The terms below have changed."));
});

test("each option label is tied to its input, and the form is described by the trust line", () => {
  const html = page();
  const ids = [...html.matchAll(/<label for="([^"]+)"/g)].map((match) => match[1]);
  assert.equal(ids.length, 3);
  for (const id of ids) assert.ok(html.includes(`<input id="${id}" type=`));

  const describedBy = /aria-describedby="([^"]+)"/.exec(html)[1];
  assert.ok(new RegExp(`id="${escapeRe(describedBy)}"[^>]*>${escapeRe(TRUST_LINE)}</p>`).test(html));
});

test("the publisher lockup sits outside the form and centres; the app wordmark stays left-aligned inside it", () => {
  const html = page();
  const lockupAt = html.indexOf('class="rk-legal-gate__lockup"');
  const formAt = html.indexOf("<form");
  const headingAt = html.indexOf("<h1");
  assert.ok(lockupAt >= 0 && lockupAt < formAt && formAt < headingAt);
  assert.ok(/class="rk-legal-gate__lockup" style="[^"]*justify-content:center/.test(html));
  assert.ok(/<h1[^>]*text-align:left/.test(html));
});

test("a parent logo replaces the mark, and without one the Orthic mark is inlined", () => {
  assert.ok(page({ parentLogoSrc: "/orthic-mark.svg" }).includes('<img src="/orthic-mark.svg" alt="" aria-hidden="true"'));
  const inline = page();
  assert.ok(!inline.includes("<img"));
  assert.ok(inline.includes('<svg viewBox="0 0 120 120"'));
});

test("agreeLabel replaces the idle Agree text", () => {
  const html = page({ agreeLabel: "Accept and continue" });
  assert.ok(html.includes(">Accept and continue</button>"));
  assert.ok(!html.includes("Agree &amp; continue"));
});

test("Quit shows by default, hides with showQuit false, and takes quitLabel", () => {
  assert.ok(page().includes(">Quit</button>"));
  assert.ok(!page({ showQuit: false }).includes("rk-legal-gate__quit"));
  const renamed = page({ quitLabel: "Close MailRight" });
  assert.ok(renamed.includes(">Close MailRight</button>"));
  assert.ok(!renamed.includes(">Quit</button>"));
});

test("tradingNameNotice: undefined keeps the default line, a string replaces it, false removes it", () => {
  assert.ok(page().includes(">Orthic Labs is a trading name of Damned Ventures LLC.</p>"));
  const replaced = page({ tradingNameNotice: "Acme Ltd, trading as Acme." });
  assert.ok(replaced.includes(">Acme Ltd, trading as Acme.</p>"));
  assert.ok(!replaced.includes("Damned Ventures"));
  assert.ok(!page({ tradingNameNotice: false }).includes("rk-legal-gate__dba"));
});

test("dbaLine is used when tradingNameNotice is unset, and tradingNameNotice wins over it", () => {
  assert.ok(page({ dbaLine: "Custom trading line." }).includes(">Custom trading line.</p>"));
  const both = page({ dbaLine: "Custom trading line.", tradingNameNotice: "Winner." });
  assert.ok(both.includes(">Winner.</p>"));
  assert.ok(!both.includes("Custom trading line."));
});

test("the eyebrow sits above the heading, the heading is the app name with the accent suffix, and a string heading replaces it", () => {
  const plain = page();
  assert.ok(!plain.includes("rk-legal-gate__eyebrow"));
  assert.ok(plain.includes('Heard<span style="color:#FF5630">Right</span></h1>'));

  const eyebrow = page({ eyebrow: "Right Suite Desktop License v1.1" });
  assert.ok(eyebrow.includes('class="rk-legal-gate__eyebrow"'));
  assert.ok(eyebrow.indexOf("Right Suite Desktop License v1.1") < eyebrow.indexOf("<h1"));

  const custom = page({ heading: "Before you use HeardRight" });
  assert.ok(custom.includes(">Before you use HeardRight</h1>"));
  const headingId = /<h1 id="([^"]+)"/.exec(custom)[1];
  assert.ok(custom.includes(`aria-labelledby="${headingId}"`));
});

test("the footer renders below the actions, and only when given", () => {
  assert.ok(!page().includes("rk-legal-gate__footer"));
  const html = page({ footer: createElement("p", null, "Need help? Email support.") });
  assert.ok(html.indexOf("rk-legal-gate__footer") > html.indexOf("rk-legal-gate__agree"));
});
