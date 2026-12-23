import test, { mock } from "node:test";
import assert from "node:assert/strict";
import { createHeldSends } from "../src/lib/heldSends";
import { freezeSettled, saveLocal, splitHold } from "../src/lib/composeSession";
import type { ComposeState } from "../src/store/types";

const settle = async () => { for (let i = 0; i < 10; i += 1) await Promise.resolve(); };

function outbox() {
  const sent: string[] = [];
  let shown: string[] = [];
  const held = createHeldSends<{ id: number; subject: string }>({
    idOf: (m) => m.id,
    fire: (m) => sent.push(m.subject),
    onChange: (all) => { shown = all.map((m) => m.subject); },
  });
  return { held, sent, shown: () => shown };
}
const first = { id: 1, subject: "first" };
const second = { id: 2, subject: "second" };

test.beforeEach(() => mock.timers.enable({ apis: ["setTimeout", "Date"], now: 1_000_000 }));
test.afterEach(() => mock.timers.reset());

test("a second send does not shorten the Undo time of the first", () => {
  const { held, sent, shown } = outbox();
  held.hold(first, Date.now() + 30_000);
  mock.timers.tick(10_000);
  held.hold(second, Date.now() + 30_000);
  assert.deepEqual([sent, shown()], [[], ["first", "second"]]);
  mock.timers.tick(19_999);
  assert.deepEqual(sent, []);
  mock.timers.tick(1);
  assert.deepEqual(sent, ["first"]);
  mock.timers.tick(10_000);
  assert.deepEqual([sent, shown()], [["first", "second"], []]);
});

test("Undo takes back the message it names and leaves the other", () => {
  const { held, sent } = outbox();
  held.hold(first, Date.now() + 5_000);
  held.hold(second, Date.now() + 5_000);
  assert.equal(held.take(1), first);
  assert.equal(held.take(1), null);
  assert.deepEqual([held.known(1), held.known(3)], [true, false]);
  mock.timers.tick(5_000);
  assert.deepEqual(sent, ["second"]);
});

test("a quit sends nothing early: it waits for what is due soon and leaves the rest", async () => {
  const { held, sent, shown } = outbox();
  held.hold(first, Date.now() + 5_000);
  held.hold(second, Date.now() + 30_000);
  let finished = false;
  const quit = held.settle(6_000).then(() => { finished = true; });
  await settle();
  assert.deepEqual([sent, finished], [[], false]);
  held.hold({ id: 3, subject: "during the quit" }, Date.now() + 30_000);
  mock.timers.tick(5_000);
  await quit;
  assert.deepEqual([sent, shown()], [["first"], ["second", "during the quit"]]);
  // The app may still wait for the first one: no other send begins that the quit would cut off.
  held.hold({ id: 4, subject: "after it" }, Date.now() + 1_000);
  mock.timers.tick(60_000);
  assert.deepEqual([sent, shown()], [["first"], ["second", "during the quit", "after it"]]);
});

test("a message the lock turned away waits without a time until it is held again", async () => {
  const { held, sent } = outbox();
  held.hold(first, null);
  mock.timers.tick(60_000);
  assert.deepEqual(sent, []);
  for (const m of held.waiting()) held.hold(m, Date.now() + 5_000);
  assert.deepEqual(held.waiting(), []);
  mock.timers.tick(5_000);
  assert.deepEqual(sent, ["first"]);
});

test("a stored deadline is read back once, and a damaged one makes an ordinary draft", () => {
  const draft = { nonce: 1, to: "you@example.com" } as unknown as ComposeState;
  const hold = { until: 1_030_000, accountId: "me@example.com", from: "Me <me@example.com>", archiveRef: null };
  assert.deepEqual(splitHold({ ...draft, hold }), { draft, hold });
  assert.deepEqual(splitHold(draft), { draft, hold: null });
  assert.deepEqual(splitHold({ ...draft, hold: { until: "soon" } } as unknown as ComposeState), { draft, hold: null });
});

test("the stored copy carries the deadline until Undo, and never without the message's files", async () => {
  const stored = new Map<string, ComposeState>();
  let refuseFiles = false;
  const host = {
    __TAURI_INTERNALS__: {
      invoke: async (_command: string, args: Record<string, unknown>) => {
        const text = Object.values(args).find((v): v is string => typeof v === "string" && v.startsWith("{"));
        const draft = JSON.parse(text ?? "null") as ComposeState;
        if (refuseFiles && draft.attachments.length) throw new Error("too large");
        stored.set(String(draft.nonce), draft);
      },
    },
  };
  Object.assign(globalThis, { window: Object.assign(globalThis, host) });
  const draft = (nonce: number, files: unknown[]) =>
    ({ accountId: "me@example.com", from: "me@example.com", to: "you@example.com", cc: "", bcc: "", subject: "s", body: "b", nonce, attachments: files, gmailDraftId: null }) as unknown as ComposeState;
  const hold = { until: 1_030_000, accountId: "me@example.com", from: "Me <me@example.com>", archiveRef: null };
  assert.equal(await saveLocal({ ...draft(1, []), hold }), true);
  assert.deepEqual(stored.get("1")?.hold, hold);
  await saveLocal(draft(1, []));
  assert.equal(stored.get("1")?.hold, undefined);
  // Once frozen for a send, no later write brings the copy back.
  const late = saveLocal({ ...draft(1, []), hold });
  await freezeSettled(1);
  stored.delete("1");
  await late;
  await saveLocal({ ...draft(1, []), subject: "changed", hold } as ComposeState);
  assert.equal(stored.has("1"), false);
  refuseFiles = true;
  assert.equal(await saveLocal({ ...draft(2, [{ filename: "a.txt", dataB64: "YQ==" }]), hold }), true);
  assert.deepEqual([stored.get("2")?.attachments, stored.get("2")?.hold], [[], undefined]);
});
