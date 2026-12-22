import assert from "node:assert/strict";
import test from "node:test";
import { HostClient, type HostPort } from "./host.js";
import { Refusal } from "./refusal.js";

interface Sent {
  v: number;
  id: string;
  method: string;
  params: Record<string, unknown>;
}

// A port the test drives: it records what the client posts and plays the host's messages and its disconnect.
function fakePort() {
  const sent: unknown[] = [];
  let onMessage: (message: unknown) => void = () => {};
  let onDisconnect: () => void = () => {};
  const port: HostPort = {
    postMessage: (message: unknown) => {
      sent.push(message);
    },
    onMessage: {
      addListener: (listener) => {
        onMessage = listener;
      },
    },
    onDisconnect: {
      addListener: (listener) => {
        onDisconnect = listener;
      },
    },
  };
  return {
    port,
    request: (index: number): Sent => sent[index] as Sent,
    reply: (message: unknown) => onMessage(message),
    disconnect: () => onDisconnect(),
  };
}

function refusedWith(code: string): (error: unknown) => boolean {
  return (error: unknown) => error instanceof Refusal && error.code === code;
}

test("host: a request goes out with the protocol version, its own id and the method, and resolves with its reply", async () => {
  const fake = fakePort();
  const client = new HostClient({ connect: () => fake.port, protocol: 1, timeoutMs: 1000, onLost: () => {} });
  const pending = client.call("status", { a: 1 });
  const sent = fake.request(0);
  assert.equal(sent.v, 1);
  assert.equal(sent.method, "status");
  assert.deepEqual(sent.params, { a: 1 });
  assert.match(sent.id, /^[0-9a-f]{32}$/);
  fake.reply({ v: 1, id: sent.id, ok: true, result: { exists: true } });
  assert.deepEqual(await pending, { exists: true });
});

test("host: a reply of another protocol version is ignored, and the right reply still answers", async () => {
  const fake = fakePort();
  const client = new HostClient({ connect: () => fake.port, protocol: 1, timeoutMs: 1000, onLost: () => {} });
  const pending = client.call("status", {});
  const sent = fake.request(0);
  fake.reply({ v: 2, id: sent.id, ok: true, result: { wrong: true } });
  fake.reply({ v: 1, id: "not-a-request", ok: true, result: { wrong: true } });
  fake.reply({ v: 1, id: sent.id, ok: true, result: { right: true } });
  assert.deepEqual(await pending, { right: true });
});

test("host: an error reply refuses with the host's code", async () => {
  const fake = fakePort();
  const client = new HostClient({ connect: () => fake.port, protocol: 1, timeoutMs: 1000, onLost: () => {} });
  const pending = client.call("fill", {});
  fake.reply({ v: 1, id: fake.request(0).id, ok: false, error: { code: "locked" } });
  await assert.rejects(pending, refusedWith("locked"));
});

test("host: an error reply without a code refuses as host_error", async () => {
  const fake = fakePort();
  const client = new HostClient({ connect: () => fake.port, protocol: 1, timeoutMs: 1000, onLost: () => {} });
  const pending = client.call("fill", {});
  fake.reply({ v: 1, id: fake.request(0).id, ok: false });
  await assert.rejects(pending, refusedWith("host_error"));
});

test("host: a reply that is not a result object is not a success", async () => {
  const fake = fakePort();
  const client = new HostClient({ connect: () => fake.port, protocol: 1, timeoutMs: 1000, onLost: () => {} });
  const pending = client.call("status", {});
  fake.reply({ v: 1, id: fake.request(0).id, ok: true, result: null });
  await assert.rejects(pending, refusedWith("host_error"));
});

test("host: no reply in time refuses as timeout", async () => {
  const fake = fakePort();
  const client = new HostClient({ connect: () => fake.port, protocol: 1, timeoutMs: 5, onLost: () => {} });
  await assert.rejects(client.call("status", {}), refusedWith("timeout"));
});

test("host: a closed port refuses every waiting request as host_unavailable, then tells the app once", async () => {
  const fake = fakePort();
  let lost = 0;
  const client = new HostClient({
    connect: () => fake.port,
    protocol: 1,
    timeoutMs: 1000,
    onLost: () => {
      lost += 1;
    },
  });
  const first = client.call("status", {});
  const second = client.call("matches", {});
  fake.disconnect();
  await assert.rejects(first, refusedWith("host_unavailable"));
  await assert.rejects(second, refusedWith("host_unavailable"));
  assert.equal(lost, 1);
});

test("host: a port that cannot be opened refuses as host_unavailable", async () => {
  const client = new HostClient({
    connect: () => {
      throw new Error("no host");
    },
    protocol: 1,
    timeoutMs: 1000,
    onLost: () => {},
  });
  await assert.rejects(client.call("status", {}), refusedWith("host_unavailable"));
});

test("host: after a close the next call opens the port again", async () => {
  const first = fakePort();
  const second = fakePort();
  let opened = 0;
  const client = new HostClient({
    connect: () => {
      opened += 1;
      return opened === 1 ? first.port : second.port;
    },
    protocol: 1,
    timeoutMs: 1000,
    onLost: () => {},
  });
  const gone = client.call("status", {});
  first.disconnect();
  await assert.rejects(gone, refusedWith("host_unavailable"));
  const pending = client.call("status", {});
  assert.equal(opened, 2);
  second.reply({ v: 1, id: second.request(0).id, ok: true, result: { again: true } });
  assert.deepEqual(await pending, { again: true });
});
