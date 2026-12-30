// The popup controller over a synthetic background: what each state shows, that one click sends one request, and that a
// refusal keeps its code.
import { test } from "node:test";
import assert from "node:assert/strict";
import { POPUP_MESSAGES, startPopup, type PopupBrowser, type PopupView } from "./popup.js";

const settle = () => new Promise((resolve) => setImmediate(resolve));

function fake(state: Record<string, unknown>, replies: Record<string, unknown> = {}, tabs: { id?: number }[] = [{ id: 4 }]) {
  const sent: Record<string, unknown>[] = [];
  const views: PopupView[] = [];
  let closed = 0;
  const api: PopupBrowser = {
    runtime: {
      sendMessage: async (message) => {
        const m = message as Record<string, unknown>;
        sent.push(m);
        return replies[m.type as string] ?? { ok: true, result: m.type === POPUP_MESSAGES.state ? state : {} };
      },
    },
    tabs: { query: async () => tabs },
  };
  const start = async () => {
    await startPopup(api, { onView: (view) => views.push(view), close: () => void closed++ });
    await settle();
  };
  return { sent, views, closed: () => closed, start };
}

const OPEN = {
  lock: "open", exists: true, unlocked: true, origin: "https://example.test",
  matches: [{ id: "i1", title: "", username: "u" }], cards: [{ id: "c1", title: "Card", label: "1111", address: null }],
  addresses: [{ id: "p1", title: "Home", label: "Town", address: "a1" }],
  pending: { username: "u", updateId: null, updateTitle: null },
};

test("popup: a lockdown, a missing or locked vault and no tab offer nothing", async () => {
  for (const [state, kind] of [
    [{ lock: "locked" }, "locked"],
    [{ lock: "unconfirmed" }, "unconfirmed"],
    [{ lock: "open", exists: false }, "noVault"],
    [{ lock: "open", exists: true, unlocked: false }, "appLocked"],
  ] as const) {
    const f = fake(state);
    await f.start();
    assert.deepEqual(f.views, [{ kind }]);
  }
  const none = fake(OPEN, {}, []);
  await none.start();
  assert.deepEqual([none.views, none.sent], [[{ kind: "noPage" }], []]);
});

test("popup: two clicks send one fill, which closes the popup", async () => {
  const f = fake(OPEN);
  await f.start();
  const view = f.views[0];
  assert.ok(view?.kind === "ready");
  view.logins[0]?.fill();
  view.logins[0]?.fill();
  await settle();
  assert.deepEqual(f.sent.slice(1), [{ type: "popup:fill", tabId: 4, itemId: "i1" }]);
  assert.equal(f.closed(), 1);
});

test("popup: a fill goes out while a save still waits, and a second save does not", async () => {
  const f = fake(OPEN, { [POPUP_MESSAGES.save]: new Promise(() => {}) });
  await f.start();
  const view = f.views[0];
  assert.ok(view?.kind === "ready");
  view.pending?.save();
  view.pending?.save();
  view.logins[0]?.fill();
  await settle();
  assert.deepEqual(f.sent.slice(1).map((m) => m.type), [POPUP_MESSAGES.save, POPUP_MESSAGES.fill]);
  assert.deepEqual([f.views.at(-1), f.closed()], [{ kind: "waiting" }, 1]);
});

test("popup: a card carries the code choice, an address its address, and a save says it was sent", async () => {
  const card = fake(OPEN);
  await card.start();
  const first = card.views[0];
  assert.ok(first?.kind === "ready");
  first.cards[0]?.fill(true);
  await settle();
  first.addresses[0]?.fill();
  await settle();
  first.pending?.save();
  await settle();
  assert.deepEqual(card.sent.slice(1), [
    { type: "popup:card", tabId: 4, itemId: "c1", withCode: true },
    { type: "popup:address", tabId: 4, itemId: "p1", addressId: "a1" },
    { type: "popup:save", tabId: 4, updateId: null },
  ]);
  assert.equal(card.views.at(-1)?.kind, "sent");
});

test("popup: a refusal shows its code with a way back, and a dismiss reads the state again", async () => {
  const f = fake(OPEN, { "popup:fill": { ok: false, code: "locked" } });
  await f.start();
  const view = f.views[0];
  assert.ok(view?.kind === "ready");
  view.logins[0]?.fill();
  await settle();
  const refused = f.views.at(-1);
  assert.ok(refused?.kind === "refused");
  assert.equal(refused.code, "locked");
  assert.equal(f.closed(), 0);
  refused.back();
  await settle();
  const again = f.views.at(-1);
  assert.ok(again?.kind === "ready");
  again.pending?.dismiss();
  await settle();
  assert.deepEqual(f.sent.slice(-2).map((m) => m.type), ["popup:dismiss", "popup:state"]);
});

test("popup: an unpaired browser shows the code to compare and nothing else", async () => {
  const f = fake({ lock: "unpaired", code: "042117" });
  await f.start();
  const view = f.views[0];
  assert.ok(view?.kind === "unpaired");
  assert.equal(view.code, "042117");
  view.retry();
  await settle();
  assert.equal(f.sent.length, 2);
});
