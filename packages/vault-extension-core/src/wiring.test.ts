// Structural checks over the compiled background and wire modules, which the behaviour tests do not assert: every host
// call that reaches the vault has a lockdown check beside it, each fill is one call and one delivery inside the fill
// transaction, a capture is kept only after the checks, and a write names the document alone.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { codeOnly } from "./build/policy.js";

const core = (name: string): string => codeOnly(readFileSync(new URL(`./${name}`, import.meta.url), "utf8"));

// The text from `from` up to the next `to`; both must be there.
function between(where: string, from: string, to: string): string {
  const start = where.indexOf(from);
  assert.equal(start >= 0, true, from);
  const end = where.indexOf(to, start + from.length);
  assert.equal(end > start, true, to);
  return where.slice(start, end);
}

test("background: every host call that reaches the vault is behind a lockdown check in the same function, or inside the fill transaction", () => {
  const pieces = `${core("background.js")}\n${core("wire.js")}`.split(/^\s*(?:export )?(?:async )?function /m);
  let seen = 0;
  for (const piece of pieces) {
    if (/(?:hostCall|wire\.call)\(\s*"(fill|profile_fill|capture|matches|status)"/.test(piece)) {
      seen += 1;
      assert.equal(/requireOpen\(|guard\(|fillTransaction\(/.test(piece), true, piece.slice(0, 60));
    }
  }
  assert.equal(seen >= 5, true); // popupState, saveCaptured, fillLogin, fillCard, fillAddress
});

test("background: each fill runs through the fill transaction, whose ports read the engine, the tab and the page", () => {
  const background = core("background.js");
  const wire = core("wire.js");
  assert.match(background, /const ports = \{\s*now,\s*confirm,\s*activeTab: requireActiveTab,\s*target: fillTarget,\s*describePage,?\s*\};/);
  assert.match(background, /function requireOpen\(operation\) \{\s*return requireOpenFor\(ports, operation\);\s*\}/);
  const count = (where: string, pattern: RegExp): number => where.match(new RegExp(pattern, "g"))?.length ?? 0;
  // The host calls that yield a secret exist only in the three fills.
  assert.equal(count(background, /"(fill|profile_fill)"/), 0);
  assert.equal(count(wire, /wire\.call\(\s*"fill"/), 1);
  assert.equal(count(wire, /wire\.call\(\s*"profile_fill"/), 2);
  const fills = [
    { name: "fillLogin", operation: "fill", approved: 0 },
    { name: "fillCard", operation: "reveal", approved: 1 },
    { name: "fillAddress", operation: "reveal", approved: 1 },
  ];
  for (const fill of fills) {
    const body = between(wire, `async function ${fill.name}(`, "\n}");
    assert.equal(count(body, /fillTransaction\(/), 1, fill.name);
    assert.equal(body.includes(`await fillTransaction(wire.ports, tabId, "${fill.operation}", {`), true, fill.name);
    // The one host call of a fill is the transaction's ask, and the one page write is its delivery.
    const ask = between(body, "ask:", "check:");
    const deliver = body.slice(body.indexOf("deliver:"));
    assert.equal(count(body, /wire\.call\(/), 1, fill.name);
    assert.equal(count(ask, /wire\.call\(/), 1, fill.name);
    assert.equal(count(ask, /untilApproved\(wire\.ports, "reveal", tabId, target,/), fill.approved, fill.name);
    assert.equal(count(body, /\b(?:written|deliverPlan)\(wire, tabId, target,/), 1, fill.name);
    assert.equal(count(deliver, /\b(?:written|deliverPlan)\(wire, tabId, target,/), 1, fill.name);
  }
});

test("background: a capture is kept only after the lockdown check, and only from the top frame content script", () => {
  const body = between(core("background.js"), "case PAGE_MESSAGES.captured:", "default:");
  assert.equal(body.indexOf("fromTopFrameContent(sender)") >= 0, true);
  assert.equal(body.indexOf('requireOpen("capture")') > body.indexOf("fromTopFrameContent(sender)"), true);
  assert.equal(body.indexOf("pending.set(") > body.indexOf('requireOpen("capture")'), true);
});

test("background: the fill message names the document, never a frame id beside it (Chromium refuses both)", () => {
  const background = core("background.js");
  assert.match(background, /send: \(tabId, documentId, message\) => api\.tabs\.sendMessage\(tabId, message, \{ documentId \}\)/);
  assert.match(core("wire.js"), /wire\.send\(tabId, target\.documentId, message\)/);
  assert.equal(/documentId(?::\s*[\w.]+)?\s*,\s*frameId\b[^:]*\}\)/.test(background), false);
});
