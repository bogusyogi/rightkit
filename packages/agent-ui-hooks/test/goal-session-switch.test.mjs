// A real HTTP server that holds a goal action while the person switches to another session.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>", { url: "http://localhost/" });
for (const [key, value] of Object.entries({
  window: dom.window,
  document: dom.window.document,
  IS_REACT_ACT_ENVIRONMENT: true,
})) {
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
}

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useGoalManagement } = await import("@rightkit/agent-ui-core/hooks/useGoalManagement");

let release;
let arrived;

const server = createServer(async (request, response) => {
  const session = /\/sessions\/([^/]+)\/goal/.exec(request.url)?.[1];
  if (request.method !== "GET") {
    const held = new Promise((resolve) => { release = resolve; });
    arrived();
    await held;
  }
  response.writeHead(200, { "content-type": "application/json" });
  response.end(JSON.stringify(request.method === "GET" ? { goal: { goalId: session } } : {}));
});

let config;
before(async () => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  config = { url: `http://127.0.0.1:${server.address().port}`, token: "fake-token" };
});
after(() => {
  server.closeAllConnections();
  server.close();
});

for (const action of ["pauseGoal", "clearActiveGoal"]) {
  test(`${action} finishing after a switch of session leaves the shown goal alone`, async () => {
    let api;
    function Probe({ sessionId }) {
      api = useGoalManagement({ config, sessionId, formatError: String, onStatus: () => {} });
      return null;
    }
    const root = createRoot(document.getElementById("root"));
    const show = async (sessionId) => {
      await act(async () => root.render(createElement(Probe, { sessionId })));
      for (let turn = 0; turn < 200 && api.activeGoal?.goalId !== sessionId; turn += 1) {
        await act(() => new Promise((resolve) => setTimeout(resolve, 5)));
      }
      assert.equal(api.activeGoal?.goalId, sessionId);
    };

    await show("alpha");
    const atServer = new Promise((resolve) => { arrived = resolve; });
    const running = api[action]();
    await atServer;
    await show("beta");
    await act(async () => {
      release();
      await running;
    });

    assert.equal(api.activeGoal?.goalId, "beta");
    await act(async () => root.unmount());
  });
}
