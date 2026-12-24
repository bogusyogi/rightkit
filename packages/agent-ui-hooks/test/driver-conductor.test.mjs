import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useDriverConductor } from "@rightkit/agent-ui-hooks/hooks/useDriverConductor";
import { setPermissionMode } from "@rightkit/agent-ui-core/lib/daemon";

const config = { url: "http://127.0.0.1:9171", token: "fake-token" };
const session = (overrides) => ({ id: "session-1", title: "Session", model: "model", workspaceRoot: "/workspace", ...overrides });
const version = { executable: "codex", installed: true, binaryVersion: "1.0.0", protocolVersion: "app-server-jsonrpc", schemaHash: "sha256:abc" };
const binding = (overrides) => ({ bindingId: "binding-1", driverKind: "codex", lifecycle: "running", version, vendorSessionId: null, ...overrides });

let realFetch;
let calls;
let routes;

beforeEach(() => {
  realFetch = globalThis.fetch;
  calls = [];
  routes = {};
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    const text = await request.text();
    const path = new URL(request.url).pathname.replace("/sessions/session-1/", "");
    calls.push({ path, headers: request.headers, body: text ? JSON.parse(text) : undefined });
    const answer = await routes[path]?.();
    return answer === undefined ? new Response("{}", { status: 404 }) : Response.json(answer);
  };
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

function mount(options) {
  let api;
  renderToStaticMarkup(createElement(function Probe() {
    api = useDriverConductor({ config, ...options });
    return null;
  }));
  return api;
}

const count = (path) => calls.filter((call) => call.path === path).length;
const bodyOf = (path) => calls.find((call) => call.path === path).body;

function codexRoutes(statuses) {
  let started = false;
  Object.assign(routes, {
    "driver/status": () => ({ sessionId: "session-1", drivers: started ? [statuses.length > 1 ? statuses.shift() : statuses[0]] : [] }),
    "/drivers/codex/discovery": () => ({ driverKind: "codex", installed: true, authRequired: false, version }),
    "driver-capabilities/leases": () => ({ leaseId: "lease-1", bindingId: "binding-1", capabilityToken: "fake-capability" }),
    "driver/start": () => {
      started = true;
      return { started: true, bindingId: "binding-1" };
    },
    "driver/prompt": () => ({ accepted: true, requestId: "req-1" }),
  });
}

test("a native session refuses a driver prompt without any daemon call", async () => {
  const api = mount({ session: session({ driverKind: "native" }) });
  assert.equal(api.ready, false);
  await assert.rejects(api.send("hello"), /native engine/);
  assert.deepEqual(calls, []);
});

test("with no binding the driver is leased, started and then prompted with the vendor's session id", async () => {
  codexRoutes([binding({ lifecycle: "starting" }), binding({ lifecycle: "ready", vendorSessionId: "vendor-real-1" })]);
  await mount({ session: session({ driverKind: "codex" }) }).send("do the thing");
  const steps = ["/drivers/codex/discovery", "driver-capabilities/leases", "driver/start", "driver/prompt"];
  assert.deepEqual(calls.map((call) => call.path).filter((path) => steps.includes(path)), steps);
  const lease = bodyOf("driver-capabilities/leases");
  assert.deepEqual([lease.driverKind, lease.binaryVersion, lease.schemaHash], ["codex", "1.0.0", "sha256:abc"]);
  const prompt = calls.find((call) => call.path === "driver/prompt");
  assert.deepEqual([prompt.body.bindingId, prompt.body.vendorSessionId, prompt.body.text], ["binding-1", "vendor-real-1", "do the thing"]);
  assert.ok([...prompt.headers].some(([name, value]) => name.endsWith("-capability-token") && value === "fake-capability"));
});

test("a runtime the daemon can open is opened and prompted through the agent runtime routes", async () => {
  Object.assign(routes, {
    "agents/session-1/runtime/open": () => ({ bindingId: "binding-session-1", vendorSessionId: null }),
    "agents/session-1/runtime/prompt": () => ({ accepted: true }),
    "driver/status": () => ({ sessionId: "session-1", drivers: [] }),
  });
  await mount({ session: session({ driverKind: "grok", allowedTools: ["read_file"] }), modelId: "grok-4" }).send("do the thing");
  const open = bodyOf("agents/session-1/runtime/open");
  assert.deepEqual(open.runtime, { kind: "authenticated_cli", providerId: "grok", modelId: "grok-4", accountProfileId: "grok/default" });
  assert.equal(open.role, "root");
  assert.deepEqual(open.toolCeiling, ["read_file"]);
  assert.equal(bodyOf("agents/session-1/runtime/prompt").text, "do the thing");
  assert.equal(count("/drivers/grok/discovery"), 0);
});

test("a later send reuses the started binding and its lease", async () => {
  codexRoutes([binding({ vendorSessionId: "vendor-99" })]);
  const api = mount({ session: session({ driverKind: "codex" }) });
  await api.send("first");
  await api.send("second");
  assert.equal(count("/drivers/codex/discovery"), 1);
  assert.equal(count("driver-capabilities/leases"), 1);
  assert.equal(count("driver/start"), 1);
  assert.deepEqual(
    calls.filter((call) => call.path === "driver/prompt").map((call) => [call.body.vendorSessionId, call.body.text]),
    [["vendor-99", "first"], ["vendor-99", "second"]],
  );
});

/** Picks a mode while the daemon is answering `route`, so after the send has begun. */
function pickDuring(route) {
  const answer = routes[route];
  const pick = {};
  routes[route] = () => {
    pick.done = setPermissionMode(config, "session-1", "plan").then(() => "written", () => "refused");
    return answer();
  };
  return pick;
}

test("a mode pick made while the driver starts is waited for before the prompt", async () => {
  codexRoutes([binding({ vendorSessionId: "vendor-99" })]);
  let answerPick;
  routes["permission-mode"] = () => new Promise((resolve) => { answerPick = resolve; });
  const pick = pickDuring("driver/start");
  const sent = mount({ session: session({ driverKind: "codex" }) }).send("go");
  await new Promise((resolve) => setTimeout(resolve, 600));
  assert.equal(count("driver/prompt"), 0);
  answerPick({});
  await sent;
  assert.equal(await pick.done, "written");
  assert.equal(count("driver/prompt"), 1);
});

test("a mode pick that fails while the driver starts stops the prompt", async () => {
  codexRoutes([binding({ vendorSessionId: "vendor-99" })]);
  const pick = pickDuring("driver/start");
  await assert.rejects(mount({ session: session({ driverKind: "codex" }) }).send("go"), /nothing was sent/);
  assert.equal(await pick.done, "refused");
  assert.equal(count("driver/prompt"), 0);
});

test("a mode pick that fails while the agent runtime opens stops the prompt", async () => {
  Object.assign(routes, {
    "agents/session-1/runtime/open": () => ({ bindingId: "binding-session-1", vendorSessionId: null }),
    "agents/session-1/runtime/prompt": () => ({ accepted: true }),
    "driver/status": () => ({ sessionId: "session-1", drivers: [] }),
  });
  const pick = pickDuring("agents/session-1/runtime/open");
  await assert.rejects(mount({ session: session({ driverKind: "grok" }) }).send("go"), /nothing was sent/);
  assert.equal(await pick.done, "refused");
  assert.equal(count("agents/session-1/runtime/prompt"), 0);
});

test("a driver that is not signed in is refused before any lease", async () => {
  routes["/drivers/claude/discovery"] = () => ({ driverKind: "claude", installed: true, authRequired: true, version });
  await assert.rejects(mount({ session: session({ driverKind: "claude" }) }).send("hello"), /not signed in/);
  assert.equal(count("driver-capabilities/leases"), 0);
  assert.equal(count("driver/start"), 0);
});
