// The poll that refreshes the process list must not cancel a send that is still running.
import { after, test } from "node:test";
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
const { usePersistentTerminal } = await import("@rightkit/terminal-ui/hooks/usePersistentTerminal");

let lists = 0;
let holdSend;
let sendArrived;
const running = { id: "p1", leaseEpoch: 1, nextInputSequence: 1 };
const server = createServer(async (request, response) => {
  const send = (body) => {
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(body));
  };
  if (request.method === "POST") {
    sendArrived();
    await holdSend;
    return send({ process: running });
  }
  if (request.url.includes("logs")) return send({ logs: {} });
  if (request.url.includes("p1")) return send({ process: running });
  lists += 1;
  return send({ processes: [running] });
});
after(() => {
  server.closeAllConnections();
  server.close();
});

const until = async (what) => {
  for (let i = 0; i < 200 && !what(); i += 1) await act(() => new Promise((done) => setTimeout(done, 10)));
  assert.ok(what());
};

test("a process poll does not cancel a send that is still running", async () => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const config = { url: `http://127.0.0.1:${server.address().port}`, token: "fake-token" };
  let terminal;
  function Harness() {
    terminal = usePersistentTerminal({ config, sessionId: "s1", workspaceRoot: "/repo", pollIntervalMs: 20 });
    return null;
  }
  const root = createRoot(document.getElementById("root"));
  await act(async () => root.render(createElement(Harness)));
  await until(() => terminal.selectedProcessId === "p1");

  let release;
  holdSend = new Promise((done) => (release = done));
  const arrived = new Promise((done) => (sendArrived = done));
  await act(async () => terminal.setInput("ls"));
  let sent;
  await act(async () => {
    sent = terminal.sendInput();
    await arrived;
  });
  const seen = lists;
  await until(() => lists > seen + 1);
  await act(async () => {
    release();
    await sent;
  });
  assert.deepEqual(terminal.history, ["ls"]);
  assert.equal(terminal.input, "");
  await act(async () => root.unmount());
});
