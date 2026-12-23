// The diagnostics log is local and content-free: only the closed field list may reach it.
import test from "node:test";
import assert from "node:assert/strict";
import { clickTrace, flushTelemetry, perfEvent, trace } from "../src/lib/telemetry";

// What the Tauri host would receive. Each batch is what one `rightkit_logs_write` carries.
const batches: Record<string, unknown>[][] = [];
(globalThis as any).window = {
  __TAURI_INTERNALS__: {
    invoke: async (_command: string, args: { events: Record<string, unknown>[] }) => void batches.push(args.events),
  },
};

test("fields outside the allow-list never reach the host", async () => {
  batches.length = 0;
  clickTrace("toolbar.trash", { folder: "sent", selected: 2, subject: "PRIVATE-SUBJECT", query: "PRIVATE-QUERY" });
  trace("ipc", "ipc.send_message", { bodyHtml: "PRIVATE-BODY", to: "PRIVATE-ADDRESS" });
  perfEvent("warn", "perf_stall", { ms: 500, draft: "PRIVATE-DRAFT" });
  await flushTelemetry();
  const events = batches.flat();
  assert.equal(events.length, 3);
  assert.doesNotMatch(JSON.stringify(batches), /PRIVATE-/);
  assert.deepEqual([events[0].topic, events[0].folder, events[0].selected], ["toolbar.trash", "sent", 2]);
  assert.equal(events[2].ms, 500);
});

test("a tight loop of traces stays bounded and says how many were dropped", async () => {
  batches.length = 0;
  for (let i = 0; i < 10_000; i++) trace("click", "fake.race", { folder: "inbox" });
  await flushTelemetry();
  const events = batches.flat();
  assert.equal(events[0].event, "logs_dropped");
  assert.equal(events[0].dropped_count, 10_000 - 256);
  assert.equal(events.length, 257);
});
