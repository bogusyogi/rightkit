// Structural checks the behaviour tests do not assert, over the core's Rust source (where the decisions are) and the
// compiled loader: every host call that reaches the vault has a lockdown check beside it, each fill is one call and one
// delivery inside the fill transaction, a capture is kept only after the checks, a write names the document alone, and
// the TypeScript that is left calls no host method of its own.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { codeOnly } from "./build/policy.js";
import { core } from "./loader.js";

const RUST = new URL("../../../../crates/rightkit-vault-extension-wasm/src/", import.meta.url);
const rust = (name: string): string => codeOnly(readFileSync(new URL(name, RUST), "utf8"));
const compiled = (name: string): string => codeOnly(readFileSync(new URL(`./${name}`, import.meta.url), "utf8"));
const background = rust("js/background.rs");

// The text from `from` up to the next `to`; both must be there.
function between(where: string, from: string, to: string): string {
  const start = where.indexOf(from);
  assert.equal(start >= 0, true, from);
  const end = where.indexOf(to, start + from.length);
  assert.equal(end > start, true, to);
  return where.slice(start, end);
}

const count = (where: string, pattern: RegExp): number => where.match(new RegExp(pattern, "g"))?.length ?? 0;

test("background: every host call that reaches the vault is behind a lockdown check in the same function, or inside the fill transaction", () => {
  const functions = background.split(/^\s*(?:pub(?:\(crate\))? )?(?:async )?fn /m);
  let seen = 0;
  for (const piece of functions) {
    if (/(?:host_call|approved)\([^)]*?"(fill|profile_fill|totp|capture|matches|status)"/.test(piece)) {
      seen += 1;
      // `ask` and `approved` are steps of the fill transaction, checked below.
      const step = /^ask\(/.test(piece);
      assert.equal(step || /require_open\(|held_for\(|lockdown::guard\(|transaction\(/.test(piece), true, piece.slice(0, 60));
    }
  }
  assert.equal(seen >= 5, true);
  assert.match(between(background, "async fn held_for", "async fn save_captured"), /require_open\(self\)/);
});

test("background: each fill runs through the fill transaction, one host answer and one page write", () => {
  const fills = [
    { fill: "fill_login", spec: "LoginFill", method: /host_call\(\s*"fill"/ },
    { fill: "fill_code", spec: "CodeFill", method: /approved\(\s*self\.bg,\s*self\.ports,\s*self\.tab,\s*target,\s*"totp"/ },
    { fill: "fill_card", spec: "CardFill", method: /approved\(\s*self\.bg,\s*self\.ports,\s*self\.tab,\s*target,\s*"profile_fill"/ },
    { fill: "fill_address", spec: "AddressFill", method: /approved\(\s*self\.bg,\s*self\.ports,\s*self\.tab,\s*target,\s*"profile_fill"/ },
  ];
  for (const one of fills) {
    const entry = between(background, `async fn ${one.fill}(`, "\n    }");
    assert.equal(count(entry, /transaction\(\s*&ports,\s*tab,\s*&/), 1, one.fill);
    assert.equal(entry.includes(one.spec), true, one.fill);
    const spec = between(background, `impl Spec<Described> for ${one.spec}<'_>`, "\n}");
    const ask = between(spec, "async fn ask(", "fn check(");
    const deliver = spec.slice(spec.indexOf("async fn deliver("));
    assert.equal(count(spec, one.method), 1, one.spec);
    assert.equal(count(ask, one.method), 1, one.spec);
    // A login fill has two ways that exclude each other: a user name step ends with its own write.
    const nameStep = one.spec === "LoginFill" ? between(deliver, "Chosen::UserName(step) =>", "};") : "";
    if (nameStep) assert.match(nameStep, /return self\.bg\.write\(self\.tab, target, message\)\.await;\s*\}\s*$/);
    assert.equal(count(nameStep, /password/i), 0, one.spec);
    assert.equal(count(deliver.replace(nameStep, ""), /self\s*\.bg\s*\.(write|deliver_plan)\(\s*self\.tab,\s*target,/), 1, one.spec);
  }
  assert.equal(count(background, /"profile_fill"/), 2);
  assert.equal(count(background, /"fill"/), 1);
});

test("background: a capture is kept only after the lockdown check, and only from the top frame content script", () => {
  const body = between(background, "async fn captured(", "async fn relay(");
  assert.equal(body.indexOf("require_open(self)") >= 0, true);
  assert.equal(body.indexOf("pending.set(") > body.indexOf("require_open(self)"), true);
  assert.match(rust("rules/routing.rs"), /content\(Action::Captured\)/);
});

test("background: the fill message names the document, never a frame id beside it (Chromium refuses both)", () => {
  const send = between(background, "async fn send_page(", "async fn write(");
  assert.match(send, /"documentId": target\.document_id/);
  assert.equal(send.includes("frameId"), false);
  // Every fill goes through it: no other send to a tab carries a fill.
  assert.match(between(background, "async fn write(", "async fn deliver_plan("), /self\.send_page\(tab, target, &message\)/);
});

test("loader: the TypeScript background names no host method, and injects one packaged file into one document", () => {
  const text = compiled("background.js");
  assert.equal(/connectNative\(|postMessage|popup\.|"(fill|profile_fill|capture|matches|status|gesture|lockdown)"/.test(text), false);
  assert.match(text.replace(/\s+/g, " "), /api\.scripting\.executeScript\(\{ target: \{ tabId, documentIds: \[documentId\] \}, files: \[script\], \}\)/);
});

test("constants: what TypeScript names is what the core uses", async () => {
  const theirs = core.constants() as Record<string, unknown>;
  const ours = (await import("./index.js")) as unknown as Record<string, unknown>;
  for (const [name, value] of Object.entries(theirs)) {
    if (name in ours) assert.deepEqual({ ...{ [name]: ours[name] } }, { [name]: value }, name);
  }
  const { BACKGROUND_DEFAULTS } = await import("./background.js");
  assert.deepEqual({ ...BACKGROUND_DEFAULTS }, core.background_defaults());
});
