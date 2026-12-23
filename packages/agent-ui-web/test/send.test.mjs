import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { SessionProvider, useSession } from "@rightkit/agent-ui-web/contexts/SessionContext";

const network = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = network;
});

function sender() {
  let send;
  function Probe() {
    send = useSession().send;
    return null;
  }
  renderToStaticMarkup(createElement(SessionProvider, null, createElement(Probe)));
  return send;
}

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
