import assert from "node:assert/strict";
import test from "node:test";
import { MAX_OFFERED_ACCOUNTS, SignInFlows, type FlowKey, chooseAccounts, FLOW_TTL_MS } from "./accounts.js";
import type { Summary } from "./frames.js";

const OFFERED: Summary[] = [
  { id: "c", title: "Work", username: "ada@work.test" },
  { id: "a", title: "Personal", username: "ada" },
  { id: "b", title: "Personal", username: "ada" },
];

const KEY: FlowKey = { tabId: 1, documentId: "DOC-1", origin: "https://login.example.com" };

test("accounts: several matches are all listed, in a stable order, and none is picked", () => {
  const choice = chooseAccounts("ada", OFFERED);
  assert.deepEqual(
    choice.candidates.map((c) => c.id),
    ["a", "b"],
  );
  assert.equal(choice.only, null);
  assert.equal(choice.refused, null);
});

test("accounts: exactly one match is the pick", () => {
  const choice = chooseAccounts("ada@work.test", OFFERED);
  assert.equal(choice.only?.id, "c");
  assert.equal(choice.candidates.length, 1);
});

test("accounts: an empty user name lists every offered login in stable order, picks none", () => {
  const first = chooseAccounts("", OFFERED);
  const second = chooseAccounts("", [...OFFERED].reverse());
  assert.deepEqual(
    first.candidates.map((c) => c.id),
    ["a", "b", "c"],
  );
  assert.deepEqual(first.candidates, second.candidates);
  assert.equal(first.only, null);
});

test("accounts: the user name must match exactly; no match, no candidate", () => {
  assert.deepEqual(chooseAccounts("Ada", OFFERED).candidates, []);
  assert.equal(chooseAccounts("Ada", OFFERED).only, null);
});

test("accounts: the input list is not reordered", () => {
  const copy = [...OFFERED];
  chooseAccounts("", OFFERED);
  assert.deepEqual(OFFERED, copy);
});

test("accounts: an oversized list is refused, never truncated", () => {
  const many: Summary[] = Array.from({ length: MAX_OFFERED_ACCOUNTS + 1 }, (_, i) => ({
    id: `id-${i}`,
    title: "t",
    username: "ada",
  }));
  assert.deepEqual(chooseAccounts("ada", many), { candidates: [], only: null, refused: "too_many" });
});

test("flows: a username page then a password page, bound to tab, document and origin", () => {
  const flows = new SignInFlows();
  flows.begin(KEY, 1000);
  assert.deepEqual(flows.current(KEY, 1000), { stage: "username", username: "" });
  assert.equal(flows.advance(KEY, "ada", 1100), true);
  assert.deepEqual(flows.current(KEY, 1100), { stage: "password", username: "ada" });
  assert.equal(flows.advance(KEY, "ada", 1200), false);
});

test("flows: a changed document or origin reads nothing and drops the flow", () => {
  for (const other of [
    { ...KEY, documentId: "DOC-2" },
    { ...KEY, origin: "https://evil.test" },
  ]) {
    const flows = new SignInFlows();
    flows.begin(KEY, 1000);
    assert.equal(flows.current(other, 1001), null);
    assert.equal(flows.size, 0);
  }
});

test("flows: another tab reads nothing and leaves the first tab's flow alone", () => {
  const flows = new SignInFlows();
  flows.begin(KEY, 1000);
  assert.equal(flows.current({ ...KEY, tabId: 2 }, 1001), null);
  assert.equal(flows.size, 1);
});

test("flows: the flow expires and never extends itself", () => {
  const flows = new SignInFlows();
  flows.begin(KEY, 1000);
  assert.equal(flows.advance(KEY, "ada", 1000 + FLOW_TTL_MS - 1), true);
  assert.equal(flows.current(KEY, 1000 + FLOW_TTL_MS), null);
  assert.equal(flows.size, 0);
});

test("flows: a refused user name does not move the flow", () => {
  const flows = new SignInFlows();
  flows.begin(KEY, 1000);
  assert.equal(flows.advance(KEY, "", 1001), false);
  assert.equal(flows.advance(KEY, "ada\n", 1001), false);
  assert.deepEqual(flows.current(KEY, 1001), { stage: "username", username: "" });
});

test("flows: a same-document, same-origin step keeps the flow; a navigation drops it", () => {
  const flows = new SignInFlows();
  flows.begin(KEY, 1000);
  assert.equal(flows.navigated(1, "DOC-1", "https://login.example.com"), false);
  assert.equal(flows.size, 1);
  assert.equal(flows.navigated(1, "DOC-2", "https://login.example.com"), true);
  assert.equal(flows.size, 0);
});

test("flows: finish removes only the matching flow; clear names the tabs", () => {
  const flows = new SignInFlows();
  flows.begin(KEY, 1000);
  assert.equal(flows.finish({ ...KEY, documentId: "DOC-2" }), false);
  assert.equal(flows.finish(KEY), true);
  flows.begin(KEY, 1000);
  flows.begin({ ...KEY, tabId: 5 }, 1000);
  assert.deepEqual(flows.clear().sort(), [1, 5]);
});
