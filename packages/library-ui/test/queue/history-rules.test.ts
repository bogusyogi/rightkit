import assert from "node:assert/strict";
import { test } from "node:test";
import { openJobSignIn } from "../../src/queue/controllers/useJobSignIn.ts";
import { historyEmptyReason, loadedRowsNotice } from "../../src/queue/lib/historyPage.ts";
import { entitledAction, truncatedAtMinutes } from "../../src/queue/lib/transcriptActions.ts";

test("an empty list says why only once a load has ended well", () => {
  const list = { loading: false, error: null, shown: 0, query: "" };
  assert.equal(historyEmptyReason(list), "nothing-yet");
  assert.equal(historyEmptyReason({ ...list, query: "cat" }), "no-match");
  assert.equal(historyEmptyReason({ ...list, loading: true }), null);
  assert.equal(historyEmptyReason({ ...list, error: "failed" }), null);
  assert.equal(historyEmptyReason({ ...list, shown: 1 }), null);
});

test("the loaded-rows notice shows only while more pages wait", () => {
  const words = (n: number) => `${n} loaded`;
  assert.equal(loadedRowsNotice(40, false, words), null);
  assert.equal(loadedRowsNotice(100, true, words), "100 loaded");
});

test("a Pro action runs for an entitled reader and offers the upgrade to anyone else", () => {
  const run = () => {};
  const upgrade = () => {};
  assert.deepEqual(entitledAction(true, run, upgrade), { offersUpgrade: false, onClick: run });
  assert.deepEqual(entitledAction(false, run, upgrade), { offersUpgrade: true, onClick: upgrade });
});

test("a cut transcript states its stop in whole minutes", () => {
  assert.equal(truncatedAtMinutes({ truncated_at_s: 1800 }), 30);
  assert.equal(truncatedAtMinutes({ truncated_at_s: 0 }), 0);
  assert.equal(truncatedAtMinutes({ truncated_at_s: null }), null);
  assert.equal(truncatedAtMinutes({}), null);
});

test("a job's sign-in is opened with its own link and a failure is reported", async () => {
  const calls: string[][] = [];
  const errors: string[] = [];
  const client = {
    signIn: (platform: string, url: string) => {
      calls.push([platform, url]);
      return Promise.reject("no browser");
    },
  };
  openJobSignIn(client, { needs_auth: null, input: "a" }, (m) => errors.push(m));
  openJobSignIn(client, { needs_auth: "instagram", input: "b" }, (m) => errors.push(m));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(calls, [["instagram", "b"]]);
  assert.deepEqual(errors, ["no browser"]);
});
