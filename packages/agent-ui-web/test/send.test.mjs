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

test("a repeat after a lost answer is the same message to the daemon, and one after a refusal is a new one", async () => {
  const nonces = [];
  const answers = [() => Promise.reject(new TypeError("offline")), () => new Response("{}", { status: 503 }), () => new Response("{}", { status: 202 })];
  globalThis.fetch = async (_url, { body }) => {
    nonces.push(JSON.parse(body).nonce);
    return answers[nonces.length - 1]();
  };
  const send = sender();
  await assert.rejects(send("hello"));
  await assert.rejects(send("hello"));
  await send("hello");
  assert.equal(nonces[0], nonces[1]);
  assert.notEqual(nonces[1], nonces[2]);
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
