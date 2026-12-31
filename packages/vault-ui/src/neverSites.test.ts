import { test } from "node:test";
import assert from "node:assert/strict";
import { createBrowserClient, type BrowserCommand } from "./browsers.js";
import { EngineError, type EngineCall } from "./engine.js";
import { createViewGuard } from "./guard.js";
import { createNeverSites } from "./neverSites.js";

const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** A fake engine over a list of made-up sites. `refuse` makes the named command fail with that code. */
function fake(refuse: Partial<Record<BrowserCommand, string>> = {}) {
  let origins = ["https://a.example", "https://b.example"];
  const sent: [BrowserCommand, unknown][] = [];
  const call = (async (cmd: BrowserCommand, input?: Record<string, unknown>) => {
    sent.push([cmd, input]);
    const code = refuse[cmd];
    if (code) throw new EngineError(code, `${code}: refused`);
    if (cmd === "vault.browser.never_remove") origins = origins.filter((o) => o !== input?.["origin"]);
    return { origins };
  }) as EngineCall<BrowserCommand>;
  let locks = 0;
  const view = createNeverSites({ client: createBrowserClient(call), guard: createViewGuard(() => { locks += 1; }) });
  return { view, sent, locks: () => locks };
}

test("the refused sites are listed, and one taken back is gone from the next read", async () => {
  const f = fake();
  f.view.load();
  await settle();
  assert.deepEqual(f.view.getState().sites, ["https://a.example", "https://b.example"]);
  await f.view.remove("https://a.example");
  await settle();
  assert.deepEqual(f.sent[1], ["vault.browser.never_remove", { origin: "https://a.example" }]);
  assert.deepEqual(f.view.getState(), { sites: ["https://b.example"], problem: undefined });
});

test("a refused removal is reported and the site stays listed", async () => {
  const f = fake({ "vault.browser.never_remove": "key_store" });
  await f.view.remove("https://a.example");
  await settle();
  assert.equal(f.view.getState().problem, "action");
  assert.deepEqual(f.view.getState().sites, ["https://a.example", "https://b.example"]);
});

test("a locked refusal ends the session and shows no list", async () => {
  const f = fake({ "vault.browser.never_list": "locked" });
  f.view.load();
  await settle();
  assert.equal(f.locks(), 1);
  assert.deepEqual(f.view.getState(), { sites: undefined, problem: undefined });
});
