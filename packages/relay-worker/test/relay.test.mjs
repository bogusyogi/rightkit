import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { after, before, test } from "node:test";
import { blake3 } from "@noble/hashes/blake3.js";
import { createTestHarness } from "wrangler";

const CHALLENGE = new TextEncoder().encode("iroh-relay handshake v1 challenge signature");
const WAIT_MS = 5000;

function device() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const key = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  return { key, id: key.toString("hex"), sign: (bytes) => sign(null, bytes, privateKey) };
}

const owner = device();
const second = device();
// The request the device link host signs with the seed of 32 bytes 7 (its own test,
// `crates/rightkit-device-link-host/src/relay_access/tests.rs`, holds the same values).
const HOST_REQUEST = {
  key: "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c",
  body: '[{"allowed":true,"at":1700000000000,"id":"abababababababababababababababababababababababababababababababab","until":null}]',
  signature:
    "a9ff31358bfa5460b4eb632a9ab9138c76ecf24a1d9d98e2563e57b535d8c8ba2b836cb22178e7e32662a5466fb78a04c1748fb6bbedf6c344dbc0e2a4fc9005",
};
let relay;
let base;

before(async () => {
  relay = createTestHarness({
    workers: [
      {
        configPath: new URL("../wrangler.toml", import.meta.url),
        vars: { OWNERS: `${owner.id},${second.id},${HOST_REQUEST.key}` },
      },
    ],
  });
  base = (await relay.listen()).url;
});

after(() => relay.close());

function within(promise, what) {
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${what}: nothing in ${WAIT_MS} ms`)), WAIT_MS);
  });
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
}

async function open(who, { signer = who, version = "iroh-relay-v2" } = {}) {
  const url = new URL("/relay", base);
  url.protocol = "ws:";
  const socket = new WebSocket(url, version);
  socket.binaryType = "arraybuffer";
  const queue = [];
  const waiting = [];
  socket.onmessage = ({ data }) => {
    const bytes = Buffer.from(data);
    const next = waiting.shift();
    if (next) next(bytes);
    else queue.push(bytes);
  };
  const closed = new Promise((resolve) => {
    socket.onclose = ({ reason }) => resolve(reason);
  });
  const read = () => within(queue.length ? queue.shift() : new Promise((resolve) => waiting.push(resolve)), "a frame");
  const challenge = await read();
  assert.equal(challenge[0], 0);
  const signature = signer.sign(blake3(challenge.subarray(1), { context: CHALLENGE }));
  socket.send(Buffer.concat([Buffer.of(1), who.key, Buffer.of(64), signature]));
  const answer = await read();
  return { socket, read, answer, closed: () => within(closed, "a close"), quiet: () => queue.length === 0 };
}

async function change(list, { signer = owner, host = new URL(base).host } = {}) {
  const body = JSON.stringify(list);
  const digest = createHash("sha256").update(body).digest("hex");
  const signature = signer.sign(Buffer.from(`rightkit-relay-access-v1\n${host}\n${digest}`)).toString("hex");
  return fetch(new URL("/access", base), {
    method: "POST",
    body,
    headers: { "x-relay-key": signer.id, "x-relay-signature": signature },
  });
}

function datagram(to, text) {
  return Buffer.concat([Buffer.of(4), to.key, Buffer.of(0), Buffer.from(text)]);
}

test("two devices exchange datagrams stamped with the real sender", async () => {
  const a = await open(owner);
  const b = await open(second);
  assert.equal(a.answer[0], 2);
  a.socket.send(datagram(second, "hello"));
  const got = await b.read();
  assert.equal(got[0], 6);
  assert.deepEqual(got.subarray(1, 33), owner.key);
  assert.equal(got.subarray(34).toString(), "hello");
  a.socket.close();
  const gone = await b.read();
  assert.deepEqual([gone[0], gone.subarray(1).toString("hex")], [8, owner.id]);
  b.socket.close();
});

test("a device off the list and a borrowed id are refused", async () => {
  const stranger = device();
  const refused = await open(stranger);
  assert.equal(refused.answer[0], 3);
  assert.equal(refused.answer.subarray(2).toString(), "not authorized");
  const borrowed = await open(owner, { signer: stranger });
  assert.equal(borrowed.answer.subarray(2).toString(), "signature invalid");
});

test("a guest is let in, and removing it cuts its open connection", async () => {
  const guest = device();
  const at = Date.now();
  assert.equal((await change([{ id: guest.id, at, until: at + 60_000, allowed: true }])).status, 200);
  const g = await open(guest);
  assert.equal(g.answer[0], 2);
  const removed = await change([{ id: guest.id, at: at + 1, until: null, allowed: false }], { signer: second });
  assert.deepEqual(await removed.json(), { applied: 1, closed: 1 });
  assert.equal(await g.closed(), "access removed");
  assert.equal((await open(guest)).answer[0], 3);
  await change([{ id: guest.id, at, until: at + 60_000, allowed: true }]);
  assert.equal((await open(guest)).answer[0], 3, "a replayed older grant must not undo a removal");
});

test("a grant that has ended admits nobody", async () => {
  const guest = device();
  const at = Date.now();
  await change([{ id: guest.id, at, until: at - 1, allowed: true }]);
  assert.equal((await open(guest)).answer[0], 3);
});

test("only an owner device, for this address, can change the list", async () => {
  const guest = device();
  const list = [{ id: guest.id, at: Date.now(), until: null, allowed: true }];
  assert.equal((await change(list, { signer: guest })).status, 403);
  assert.equal((await change(list, { host: "other.example" })).status, 403);
  assert.equal((await change([{ ...list[0], at: Date.now() + 3_600_000 }])).status, 400);
  assert.equal((await open(guest)).answer[0], 3);
});

test("the device link host's own signed request is taken", async () => {
  const send = (body) =>
    relay.fetch("https://relay.example/access", {
      method: "POST",
      body,
      headers: { "x-relay-key": HOST_REQUEST.key, "x-relay-signature": HOST_REQUEST.signature },
    });
  assert.equal((await send(HOST_REQUEST.body.replace("true", "false"))).status, 403);
  assert.ok((await send(HOST_REQUEST.body)).ok);
});

test("a second connection of one device takes over, and the first gets its turn back", async () => {
  const first = await open(second);
  const later = await open(second);
  assert.deepEqual([...(await first.read())], [13, 1]);
  const a = await open(owner);
  a.socket.send(datagram(second, "one"));
  assert.equal((await later.read()).subarray(34).toString(), "one");
  later.socket.close();
  assert.deepEqual([...(await first.read())], [13, 0]);
  a.socket.send(datagram(second, "two"));
  assert.equal((await first.read()).subarray(34).toString(), "two");
  a.socket.close();
  first.socket.close();
});

test("a ping is answered and a malformed frame ends the connection", async () => {
  const a = await open(owner, { version: "iroh-relay-v1" });
  a.socket.send(Buffer.from([9, 1, 2, 3, 4, 5, 6, 7, 8]));
  assert.deepEqual([...(await a.read())], [10, 1, 2, 3, 4, 5, 6, 7, 8]);
  a.socket.send(Buffer.of(4, 1));
  assert.equal(await a.closed(), "invalid frame");
});
