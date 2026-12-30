import assert from "node:assert/strict";
import { test } from "node:test";
import { EngineError } from "./engine.js";
import { createSetAside } from "./setAsideController.js";

const MOVED = { folder: "/made-up/set-aside-2000-01-01", unsent: true };

test("nothing moves until the question is confirmed, and it moves once", async () => {
  let asked = 0;
  let changed = 0;
  const aside = createSetAside({ vault: { setAside: async () => { asked += 1; return MOVED; } }, onChanged: () => { changed += 1; } });
  await aside.confirm();
  aside.ask();
  aside.cancel();
  await aside.confirm();
  assert.equal(asked, 0);
  aside.ask();
  await Promise.all([aside.confirm(), aside.confirm()]);
  assert.deepEqual([asked, changed], [1, 1]);
  assert.deepEqual(aside.get(), { step: "done", moved: MOVED, refusal: undefined });
});

test("a refusal comes out as the engine's code and the vault state is read again", async () => {
  let changed = 0;
  const setAside = async (): Promise<typeof MOVED> => { throw new EngineError("travel_away", "refused"); };
  const aside = createSetAside({ vault: { setAside }, onChanged: () => { changed += 1; } });
  aside.ask();
  await aside.confirm();
  assert.deepEqual(aside.get(), { step: "idle", moved: undefined, refusal: "travel_away" });
  assert.equal(changed, 1);
});
