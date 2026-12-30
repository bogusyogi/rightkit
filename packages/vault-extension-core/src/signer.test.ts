// The signer over an in-memory record: the signature covers the exact body, and the counter only rises.
import { test } from "node:test";
import assert from "node:assert/strict";
import { webCryptoSigner, type SignerRecord, type SignerStore } from "./signer.js";
import { HostClient, type HostPort } from "./host.js";

function memory(): SignerStore {
  let kept: SignerRecord | undefined;
  return {
    load: async () => kept,
    save: async (record) => void (kept = record),
  };
}

const bytes = (text: string) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

test("signer: the signature verifies over the body as sent, and each request counts higher", async () => {
  const signer = webCryptoSigner(memory());
  const [first, second] = await Promise.all([signer.sign("status", {}), signer.sign("matches", { origin: "o" })]);
  assert.equal(first.key, await signer.publicKey());
  assert.equal(first.key, second.key);
  assert.equal(bytes(first.key).length, 65);
  assert.deepEqual(JSON.parse(first.body), { method: "status", params: {}, counter: 1 });
  assert.equal(JSON.parse(second.body).counter, 2);
  const key = await crypto.subtle.importKey("raw", bytes(first.key), { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
  const good = await crypto.subtle.verify(
    { name: "ECDSA", hash: "SHA-256" },
    key,
    bytes(first.signature),
    new TextEncoder().encode(first.body),
  );
  assert.ok(good);
});

test("host client: with a signer everything but hello and pair leaves signed, in counter order", async () => {
  const posted: { id: string; method: string; params: Record<string, unknown> }[] = [];
  let answer: (message: unknown) => void = () => {};
  const port: HostPort = {
    postMessage: (message) => {
      const m = message as (typeof posted)[number];
      posted.push(m);
      queueMicrotask(() => answer({ v: 1, id: m.id, ok: true, result: {} }));
    },
    onMessage: { addListener: (listener) => void (answer = listener) },
    onDisconnect: { addListener: () => {} },
  };
  const client = new HostClient({
    connect: () => port,
    protocol: 1,
    timeoutMs: 5000,
    onLost: () => {},
    signer: webCryptoSigner(memory()),
  });
  await Promise.all([client.call("status", {}), client.call("pair", { key: "k" }), client.call("lockdown", {})]);
  assert.deepEqual(
    posted.map((m) => m.method).sort(),
    ["pair", "signed", "signed"],
  );
  const counters = posted.filter((m) => m.method === "signed").map((m) => JSON.parse(m.params.body as string));
  assert.deepEqual(counters.map((b) => [b.method, b.counter]), [["status", 1], ["lockdown", 2]]);
});
