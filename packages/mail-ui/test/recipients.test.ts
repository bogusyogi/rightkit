import test, { mock } from "node:test";
import assert from "node:assert/strict";
import { createSuggestionSearch } from "../src/lib/suggestionSearch";
import { chipRemoveProps, withoutChip } from "../src/models/useRecipientField";

const settle = async () => { for (let i = 0; i < 5; i += 1) await Promise.resolve(); };

test("a suggestion search answers only while it is the newest and not cancelled", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  const shown: Array<string | null> = [];
  const search = createSuggestionSearch<string>(110);
  const show = (found: string | null) => shown.push(found);
  let reply = (_: string) => {};
  search.start(() => new Promise((resolve) => { reply = resolve; }), show);
  mock.timers.tick(110);
  search.cancel(); // picked, cleared or left while the search runs
  reply("late");
  await settle();
  search.start(async () => "waiting", show);
  search.cancel();
  mock.timers.tick(110);
  await settle();
  assert.deepEqual(shown, []);
  search.start(async () => "old", show);
  search.start(async () => "new", show);
  mock.timers.tick(110);
  await settle();
  search.start(async () => { throw new Error("offline"); }, show);
  mock.timers.tick(110);
  await settle();
  assert.deepEqual(shown, ["new", null]);
  mock.timers.reset();
});

test("removing a recipient keeps the others and what is being typed", () => {
  assert.equal(withoutChip("a@example.com, b@example.com, car", 0), "b@example.com, car");
  assert.equal(withoutChip("a@example.com, car", 0), "car");
  assert.equal(withoutChip("a@example.com, ", 0), "");
});

test("a chip is removed once per mouse click and once per key press", () => {
  let removed = 0;
  const props = chipRemoveProps(() => { removed += 1; });
  const preventDefault = () => {};
  props.onMouseDown({ preventDefault });
  props.onClick({ detail: 1, preventDefault }); // the click that follows the mouse down
  assert.equal(removed, 1);
  props.onClick({ detail: 0, preventDefault }); // Enter or Space on the button
  assert.equal(removed, 2);
});
