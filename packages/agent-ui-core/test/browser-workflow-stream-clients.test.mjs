import { test, afterEach } from "node:test";
import assert from "node:assert/strict";
import { createBrowserWorkspaceClient } from "@rightkit/agent-ui-core/lib/daemon/browserWorkspace";
import { listCliProviders, mutateCliProvider } from "@rightkit/agent-ui-core/lib/daemon/cli-providers";
import {
  environmentKindLabel,
  groupAttentionByState,
  hasUrgentAttention,
  pickRuntimeSupportedEnvironment,
} from "@rightkit/agent-ui-core/lib/daemon/delivery-environments-attention";
import { listWorkflowInbox, listWorkflowRuns, listWorkflows, startWorkflowRun } from "@rightkit/agent-ui-core/lib/daemon/workflows";
import { openEventStream, replayEventPages, sendMessage } from "@rightkit/agent-ui-core/lib/daemon";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

const config = { url: "http://127.0.0.1:5057", token: "test" };
const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
function answer(reply) {
  const calls = [];
  globalThis.fetch = async (input, init = {}) => {
    calls.push({ url: String(input), method: init.method ?? "GET", headers: new Headers(init.headers), body: init.body, signal: init.signal });
    return reply(calls.at(-1), calls.length);
  };
  return calls;
}

const browser = () => createBrowserWorkspaceClient({ baseUrl: config.url, token: config.token });
const workspace = `${config.url}/sessions/s1/browser/workspace`;

test("the browser workspace is read from the session's workspace route", async () => {
  const calls = answer(() => json({ paused: false, profileKind: "ephemeral" }));
  const out = await browser().getWorkspace("s1");
  assert.equal(out.profileKind, "ephemeral");
  assert.equal(calls[0].url, workspace);
  assert.equal(calls[0].method, "GET");
});

test("opening a browser session posts the page and name", async () => {
  const calls = answer(() => json({ sessionId: "bs-1" }));
  await browser().openSession("s1", "http://127.0.0.1:5173/", "shared");
  assert.equal(calls[0].url, `${workspace}/open`);
  assert.equal(calls[0].method, "POST");
  assert.deepEqual(JSON.parse(calls[0].body), { url: "http://127.0.0.1:5173/", name: "shared" });
});

test("sending an annotation posts to its send route", async () => {
  const calls = answer(() => json({ annotationId: "ann-1" }));
  await browser().sendAnnotation("s1", "ann-1");
  assert.equal(calls[0].url, `${workspace}/annotations/ann-1/send`);
  assert.equal(calls[0].method, "POST");
});

test("back and forward post the selected browser session to their history route", async () => {
  for (const direction of ["back", "forward"]) {
    const calls = answer(() => json({ direction }));
    await browser()[direction]("s1", "browser-1");
    assert.equal(calls[0].url, `${workspace}/${direction}`);
    assert.equal(calls[0].method, "POST");
    assert.deepEqual(JSON.parse(calls[0].body), { sessionId: "browser-1" });
  }
});

test("a refused browser request throws the daemon's message", async () => {
  answer(() => json({ code: "capability_denied", message: "nope" }, 403));
  await assert.rejects(browser().getWorkspace("s1"), /nope/);
});

const snapshot = {
  providers: [
    {
      providerId: "codex",
      displayName: "Codex CLI",
      installed: true,
      executable: "/usr/bin/codex",
      binaryVersion: "1",
      executableSha256: "digest",
      transport: "codex_app_server",
      auth: { mode: "native_cli_account", detectedSignedIn: true, launchReady: true, source: "managed_cli", state: "configured", accountLabel: "default" },
      harness: { eligibility: "harness_verification_required", attestationId: null },
      models: { available: true, items: [], source: "native" },
      repairActions: [],
    },
  ],
};

test("an invalid CLI discovery body is refused", async () => {
  answer(() => json({ nope: true }));
  await assert.rejects(listCliProviders(config), /invalid provider snapshot/);
});

test("a malformed CLI auth field is refused", async () => {
  const [provider] = snapshot.providers;
  answer(() => json({ providers: [{ ...provider, auth: { ...provider.auth, launchReady: "yes" } }] }));
  await assert.rejects(listCliProviders(config), /invalid provider snapshot/);
});

test("a CLI mutation returns the live state read after its acknowledgement", async () => {
  const calls = answer((call, count) => json(count === 1 ? { accepted: true } : snapshot));
  assert.deepEqual(await mutateCliProvider(config, "codex", "verify-harness"), snapshot);
  assert.match(calls[0].url, /\/cli-providers\/codex\/verify-harness$/);
});

const env = (id, kind, runtimeSupported) => ({ id, kind, runtimeSupported });

test("the first runtime-supported environment is picked, or none", () => {
  const list = [env("ssh", "ssh", false), env("worktree", "worktree", true), env("local", "local", true)];
  assert.equal(pickRuntimeSupportedEnvironment(list).id, "worktree");
  assert.equal(pickRuntimeSupportedEnvironment([list[0]]), null);
});

test("every environment kind has a label", () => {
  assert.deepEqual(["local", "worktree", "ssh", "wsl", "configuredRemote"].map(environmentKindLabel), [
    "Local",
    "Worktree",
    "SSH",
    "WSL",
    "Configured remote",
  ]);
});

test("attention items are grouped by state", () => {
  const items = ["needsInput", "failed", "unread", "snoozed", "needsInput"].map((state, index) => ({ id: String(index), state }));
  const grouped = groupAttentionByState(items);
  assert.deepEqual(grouped.needsInput.map((item) => item.id), ["0", "4"]);
  assert.deepEqual(grouped.failed.map((item) => item.id), ["1"]);
  assert.deepEqual(grouped.unread.map((item) => item.id), ["2"]);
  assert.deepEqual(grouped.snoozed.map((item) => item.id), ["3"]);
});

test("attention is urgent for input needed or a failure", () => {
  assert.equal(hasUrgentAttention([{ state: "unread" }]), false);
  assert.equal(hasUrgentAttention([{ state: "needsInput" }]), true);
  assert.equal(hasUrgentAttention([{ state: "failed" }]), true);
});

test("the workflow client uses the engine's authenticated routes", async () => {
  const calls = answer(() => json({ items: [] }));
  await listWorkflows(config);
  await listWorkflowRuns(config);
  await listWorkflowInbox(config);
  await startWorkflowRun(config, "wfd_demo");
  assert.deepEqual(
    calls.map((call) => call.url),
    ["/workflows", "/runs", "/workflow-inbox", "/workflows/wfd_demo/runs"].map((path) => `${config.url}${path}`),
  );
  assert.equal(calls[0].headers.get("authorization"), "Bearer test");
});

test("a message sends reference metadata apart from the image bytes", async () => {
  const reference = {
    id: "repo:acme/widget",
    kind: "repository",
    destination: "https://github.com/acme/widget",
    provenance: { source: "composer", createdAt: "2026-07-21T00:00:00Z", trust: "user" },
    actions: ["open"],
  };
  const image = { type: "image", data: "AAAA", mimeType: "image/png", id: "image-1" };
  const calls = answer(() => json({ accepted: true }));
  await sendMessage(config, "session-1", "inspect this", "nonce-1", [image], "/workspace", [reference]);
  const body = JSON.parse(calls[0].body);
  assert.deepEqual(body.attachments, [image]);
  assert.deepEqual(body.references, [reference]);
  assert.equal(body.workspaceRoot, "/workspace");
});

const event = (seq, $kind = "assistantDelta") => ({ $kind, seq, sessionId: "s1", createdAt: "2026-10-17T00:00:00Z" });

test("replay pages from the last cursor until complete, in order", async () => {
  const calls = answer((call, count) =>
    count === 1
      ? json({ events: [event(6), event(7)], next: 7, complete: false })
      : json({ events: [event(8), event(9)], next: 9, complete: true }),
  );
  const seen = [];
  assert.equal(await replayEventPages(config, "s1", 5, (item) => seen.push(item.seq)), 9);
  assert.deepEqual(seen, [6, 7, 8, 9]);
  assert.deepEqual(calls.map((call) => new URL(call.url).searchParams.get("after")), ["5", "7"]);
  assert.equal(new URL(calls[0].url).pathname, "/sessions/s1/events/replay");
});

test("a resync request replays the gap, then reconnects after the replayed cursor", async (t) => {
  let reconnected;
  const done = new Promise((resolve) => (reconnected = resolve));
  let streams = 0;
  const calls = answer((call) => {
    if (new URL(call.url).pathname.endsWith("/events/replay")) return json({ events: [event(6, "toolCallStarted"), event(7, "toolCallStarted")], next: 7, complete: true });
    streams += 1;
    if (streams === 1) {
      const frames = [event(5, "toolCallStarted"), event(999, "streamResyncRequired")];
      return new Response(frames.map((frame) => `data: ${JSON.stringify(frame)}\n\n`).join(""), { status: 200 });
    }
    reconnected();
    const open = new ReadableStream({
      start(controller) {
        call.signal.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")));
      },
    });
    return new Response(open, { status: 200 });
  });
  const seen = [];
  const stop = openEventStream(config, "s1", 4, (item) => seen.push(item.seq), () => {});
  t.after(stop);
  const limit = setTimeout(reconnected, 5000);
  await done;
  clearTimeout(limit);
  assert.deepEqual(seen, [5, 6, 7]);
  assert.deepEqual(
    calls.map((call) => [new URL(call.url).pathname.split("/").pop(), new URL(call.url).searchParams.get("after")]),
    [["events", "4"], ["replay", "5"], ["events", "7"]],
  );
});

test("live text does not move the resume cursor of the browser stream", async (t) => {
  let reconnected;
  const done = new Promise((resolve) => (reconnected = resolve));
  let streams = 0;
  const calls = answer((call) => {
    streams += 1;
    if (streams === 1) {
      const frames = [event(5, "toolCallStarted"), event(6, "assistantDelta")];
      return new Response(frames.map((frame) => `data: ${JSON.stringify(frame)}\n\n`).join(""), { status: 200 });
    }
    reconnected();
    const open = new ReadableStream({
      start(controller) {
        call.signal.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")));
      },
    });
    return new Response(open, { status: 200 });
  });
  const stop = openEventStream(config, "s1", 4, () => {}, () => {});
  t.after(stop);
  const limit = setTimeout(reconnected, 5000);
  await done;
  clearTimeout(limit);
  assert.deepEqual(calls.map((call) => new URL(call.url).searchParams.get("after")), ["4", "5"]);
});
