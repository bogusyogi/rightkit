// A transferred buffer is detached in the sender, and filling a detached array throws. The fake worker here really
// transfers, as a browser's does.
import { test } from "node:test";
import assert from "node:assert/strict";
import { VaultClient } from "./client.js";

test("a secret sent to the worker is moved, and the call still answers", async () => {
  const received: number[] = [];
  const worker = Object.assign(new EventTarget(), {
    postMessage(message: { seq: number; params: { bytes: Uint8Array } }, transfer?: ArrayBuffer[]) {
      const moved = structuredClone(message, { transfer: transfer ?? [] });
      received.push(...moved.params.bytes);
      queueMicrotask(() => worker.dispatchEvent(new MessageEvent("message", { data: { seq: moved.seq, ok: true, result: "read" } })));
    },
    terminate() {},
  });
  queueMicrotask(() => worker.dispatchEvent(new MessageEvent("message", { data: { ready: true } })));
  const client = new VaultClient(() => worker as unknown as Worker);
  const bytes = new Uint8Array([1, 2, 3]);
  assert.equal(await client.call("import_file", { source: "nordpass_csv", bytes }, [bytes]), "read");
  assert.deepEqual(received, [1, 2, 3]);
  assert.equal(bytes.byteLength, 0);
});
