import { after, test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { Worker } from "node:worker_threads";
import { wireStatus } from "./broker-admission.mjs";

// A Unix socket path holds 104 bytes on macOS and the suite's TMPDIR is already near that, so sockets go under /tmp.
const sockets = process.platform === "win32" ? null : fs.mkdtempSync("/tmp/rk-");
after(() => { if (sockets) fs.rmSync(sockets, { recursive: true, force: true }); });
const endpointOf = (name) => (sockets ? path.join(sockets, `${name}.sock`) : `\\\\.\\pipe\\rk-status-deadline-${process.pid}-${name}`);

// 2026-12-02 pack18: an in-process scan held the gate's event loop for 14 s; the STATUS answer was on the pipe when the
// loop came free, but the overdue 15 s timer ran first and the probe reported the broker silent.
test("wireStatus: an answer that arrived while the event loop was held wins over a deadline that came due meanwhile", async (t) => {
  const endpoint = endpointOf("held");
  // The broker stands in on its own thread (its own event loop), so it answers while this loop is held.
  const broker = new Worker(`
    const net = require("node:net"); const { parentPort, workerData } = require("node:worker_threads");
    const server = net.createServer((socket) => socket.once("data", (line) => {
      const { id } = JSON.parse(String(line));
      parentPort.postMessage("asked");
      setTimeout(() => socket.write(JSON.stringify({ type: "STATUS", id, state: "READY" }) + "\\n"), 30);
    }));
    server.listen(workerData, () => parentPort.postMessage("listening"));
  `, { eval: true, workerData: endpoint });
  t.after(() => broker.terminate());
  await new Promise((resolve) => broker.once("message", resolve));
  const asked = new Promise((resolve) => broker.once("message", resolve));
  const pending = wireStatus({ endpoint, protocol: "p", runtime: {}, id: "runtime-health-probe", timeoutMs: 150 });
  await asked;
  const until = performance.now() + 400;
  while (performance.now() < until) { /* the held loop: the answer lands on the pipe, the deadline passes */ }
  const frame = await pending;
  assert.equal(frame?.state, "READY");
});

test("wireStatus: a broker that never answers still times out", async (t) => {
  const endpoint = endpointOf("silent");
  const server = net.createServer(() => {});
  await new Promise((resolve) => server.listen(endpoint, resolve));
  t.after(() => server.close());
  // Use the same monotonic timer queue as wireStatus. This marker must fire before the timeout result.
  const timeoutMs = 100;
  let deadlineReached = false;
  const deadline = setTimeout(() => { deadlineReached = true; }, timeoutMs);
  t.after(() => clearTimeout(deadline));
  assert.equal(await wireStatus({ endpoint, protocol: "p", runtime: {}, id: "runtime-health-probe", timeoutMs }), null);
  assert.ok(deadlineReached, "the probe returned before the 100 ms deadline");
});
