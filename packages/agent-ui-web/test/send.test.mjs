import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { SessionProvider, useSession } from "@rightkit/agent-ui-web/contexts/SessionContext";

const network = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = network;
});

function client() {
  let session;
  function Probe() {
    session = useSession();
    return null;
  }
  renderToStaticMarkup(createElement(SessionProvider, null, createElement(Probe)));
  return session;
}

const sender = () => client().send;

test("a message the daemon refuses is reported to the sender", async () => {
  globalThis.fetch = async () => new Response("{}", { status: 503 });
  await assert.rejects(sender()("hello"), /503/);
  globalThis.fetch = async () => {
    throw new TypeError("offline");
  };
  await assert.rejects(sender()("hello"), /offline/);
});

test("a message the daemon takes resolves", async () => {
  globalThis.fetch = async () => new Response("{}", { status: 202 });
  await sender()("hello");
});

/** Sends "hello" once for each answer and returns the nonces the daemon saw. */
async function nonces(...answers) {
  const seen = [];
  globalThis.fetch = async (_url, { body }) => {
    seen.push(JSON.parse(body).nonce);
    return answers[seen.length - 1]();
  };
  const send = sender();
  for (const _ of answers) await send("hello").catch(() => {});
  return seen;
}
const lost = () => Promise.reject(new TypeError("offline"));
const refusal = (status, code, effectState) => () => Response.json({ code, effectState }, { status });
const taken = () => new Response("{}", { status: 202 });

test("a repeat keeps its nonce until the daemon takes the message", async () => {
  const seen = await nonces(lost, refusal(409, "idempotency_outcome_pending", "unknown"), refusal(503, "idempotency_unavailable", "none"), taken, taken);
  assert.equal(new Set(seen.slice(0, 4)).size, 1);
  assert.notEqual(seen[3], seen[4]);
  assert.equal(new Set(await nonces(() => new Response("bad gateway", { status: 502 }), taken)).size, 1);
});

test("a repeat of a message the daemon did nothing with, or cannot match, is a new one", async () => {
  assert.equal(new Set(await nonces(refusal(503, "idempotency_unavailable", "none"), taken)).size, 2);
  assert.equal(new Set(await nonces(lost, refusal(409, "idempotency_key_conflict", "none"), taken)).size, 2);
});

test("a message refused after a new session was opened is still reported", async () => {
  let refuse;
  globalThis.fetch = (url) =>
    url.endsWith("/messages") ? new Promise((resolve) => (refuse = resolve)) : Promise.resolve(Response.json({ id: "s2", title: "", model: "" }));
  const { send, createSession } = client();
  const sent = send("hello");
  await createSession({ workspaceRoot: "/work" });
  refuse(new Response("{}", { status: 503 }));
  await assert.rejects(sent, /503/);
});
