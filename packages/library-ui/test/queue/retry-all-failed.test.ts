import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { QueueClient } from "../../src/queue/controllers/queueClient";
import { useQueueActions, type QueueActionLabels } from "../../src/queue/controllers/useQueueActions";
import type { QueueStore } from "../../src/queue/controllers/useQueueStore";
import type { DisplayJob } from "../../src/queue/contract";

const row = (id: string, input: string, stage: string, error: string | null = null) =>
  ({ id, input, kind: "youtube", stage, pct: 0, media: null, needs_auth: null, error }) as unknown as DisplayJob;

/** Runs the hook's own "Retry all" once over `rows`; `answer` is what the backend does with the links. */
async function retryAll(rows: DisplayJob[], answer: () => Promise<DisplayJob[]>) {
  let jobs = rows;
  const removed: string[] = [];
  const errors: string[] = [];
  const store = {
    jobs,
    setJobs: (change: (js: DisplayJob[]) => DisplayJob[]) => {
      jobs = change(jobs);
    },
    jobsRef: { current: jobs },
    earlyEventsRef: { current: new Map() },
    touchedRef: { current: new Set() },
    removedRef: { current: new Set() },
    insertJobs: () => assert.fail("the swap is one change, not an insert"),
  } as unknown as QueueStore;
  const client = {
    addJobs: answer,
    removeJob: async (id: string) => {
      removed.push(id);
    },
  } as unknown as QueueClient;
  let actions: ReturnType<typeof useQueueActions> | undefined;
  renderToStaticMarkup(
    createElement(() => {
      actions = useQueueActions({
        client,
        store,
        notify: () => {},
        reportError: (message) => errors.push(message),
        labels: { alreadyQueued: () => "already queued" } as unknown as QueueActionLabels,
      });
      return null;
    }),
  );
  assert.ok(actions);
  await actions.retryAllFailed();
  return { rows: jobs.map((j) => [j.id, j.stage, j.error ?? null]), removed, errors };
}

const failed = [
  row("old-a", " https://example.com/a", "error", "network"),
  row("old-b", "https://example.com/b", "error", "gone"),
];

test("a partly accepted retry swaps the accepted jobs in and keeps the refused ones", async () => {
  const partial = { accepted: [row("new-a", "https://example.com/a", "queued")], error: "engine is down", duplicates: [] };
  const after = await retryAll(failed, () => Promise.reject(partial));
  assert.deepEqual(after.rows, [
    ["new-a", "queued", null],
    ["old-b", "error", "gone"],
  ]);
  assert.deepEqual(after.removed, ["old-a"]);
  assert.deepEqual(after.errors, ["engine is down"]);
});

test("a refused retry leaves every row, an accepted one replaces them all", async () => {
  const refused = await retryAll(failed, () => Promise.reject("engine is down"));
  assert.deepEqual(refused.rows.map(([id]) => id), ["old-a", "old-b"]);
  assert.deepEqual(refused.removed, []);

  const accepted = await retryAll(failed, async () => [
    row("new-a", "https://example.com/a", "queued"),
    row("new-b", "https://example.com/b", "queued"),
  ]);
  assert.deepEqual(accepted.rows.map(([id]) => id), ["new-a", "new-b"]);
  assert.deepEqual(accepted.removed, ["old-a", "old-b"]);
  assert.deepEqual(accepted.errors, []);
});
