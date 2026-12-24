// A real HTTP server that keeps skills by fingerprint, as the daemon does.
import { after, afterEach, before, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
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
const { useSkillsRuntime } = await import("@rightkit/agent-ui-components/hooks/useSkillsRuntime");

const hash = (text) => createHash("sha256").update(text).digest("hex");
const formatError = (error) => error.message;
const onStatus = () => {};
let disk;
let hold;
let arrived;
let failed;

const server = createServer(async (request, response) => {
  const slug = request.url.split("/").pop();
  let raw = "";
  for await (const chunk of request) raw += chunk;
  const answer = (status, extra) => {
    const content = disk[slug] ?? "";
    response.writeHead(status, { "content-type": "application/json" });
    response.end(JSON.stringify({ skill: { slug, enabled: true }, content, fingerprint: hash(content), ...extra }));
  };
  const key = `${request.method} ${slug}`;
  arrived[key]?.();
  await hold[key];
  if (key === failed) return answer(500, { error: "no" });
  if (request.method === "POST" || slug === "proposals" || slug === "training-runs") return answer(200, lists);
  if (request.method !== "PUT") return answer(200);
  const body = JSON.parse(raw);
  if (body.expectedFingerprint !== hash(disk[slug])) return answer(409, { error: "the skill changed" });
  disk[slug] = body.content;
  return answer(200, { saved: true });
});

const lists = { proposals: [], versions: [], runs: [], skills: [], skillDirs: [] };
let api;
let root;

before(async () => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
});
after(() => {
  server.closeAllConnections();
  server.close();
});
beforeEach(async () => {
  disk = { notes: "as read", plans: "the plans" };
  hold = {};
  arrived = {};
  failed = null;
  const config = { url: `http://127.0.0.1:${server.address().port}`, token: "fake-token" };
  root = createRoot(dom.window.document.getElementById("root"));
  const Probe = () => {
    api = useSkillsRuntime({ config, formatError, onStatus });
    return null;
  };
  await act(async () => root.render(createElement(Probe)));
  await act(() => api.inspectSkill("notes"));
  assert.equal(api.selectedSkillContent, "as read");
});
afterEach(async () => act(async () => root.unmount()));

const type = (text) => act(async () => api.setSelectedSkillContent(text));

/** Starts `run`, holds the request `key` at the server, does `meanwhile`, then lets it answer. */
async function during(key, run, meanwhile) {
  let release;
  hold[key] = new Promise((resolve) => { release = resolve; });
  const reached = new Promise((resolve) => { arrived[key] = resolve; });
  let running;
  await act(async () => {
    running = run();
    await reached;
  });
  hold[key] = null;
  await meanwhile();
  await act(async () => {
    release();
    await running;
  });
}

test("a skill that changed since it was read is not overwritten, and the draft stays", async () => {
  await type("my draft");
  disk.notes = "someone else's";
  await act(() => api.saveSelectedSkill());
  assert.equal(disk.notes, "someone else's");
  assert.equal(api.selectedSkillContent, "my draft");
  assert.equal(api.skillConflict.content, "someone else's");
  assert.ok(api.skillError);

  // A second Save is no answer to the conflict; keeping the draft is.
  await act(() => api.saveSelectedSkill());
  assert.equal(disk.notes, "someone else's");
  await act(async () => api.keepSkillDraft());
  assert.equal(api.skillError, null);
  await act(() => api.saveSelectedSkill());
  assert.equal(disk.notes, "my draft");
  assert.equal(api.skillConflict, null);
});

test("reading the skill again takes the newer text", async () => {
  await type("my draft");
  disk.notes = "someone else's";
  await act(() => api.toggleSelectedSkill());
  await act(() => api.saveSelectedSkill());
  await act(() => api.inspectSkill("notes"));
  assert.equal(api.skillConflict, null);
  assert.equal(api.selectedSkillContent, "someone else's");
});

test("text typed while a save runs stays and can be saved next", async () => {
  await type("sent");
  await during("PUT notes", () => api.saveSelectedSkill(), () => type("typed since"));
  assert.equal(disk.notes, "sent");
  assert.equal(api.selectedSkillContent, "typed since");
  await act(() => api.saveSelectedSkill());
  assert.equal(disk.notes, "typed since");
});

test("a late answer for one skill never lands in another", async () => {
  await during("GET notes", () => api.inspectSkill("notes"), () => act(() => api.inspectSkill("plans")));
  assert.equal(api.selectedSkillContent, "the plans");
  await act(() => api.inspectSkill("notes"));
  await type("sent");
  await during("PUT notes", () => api.saveSelectedSkill(), () => act(() => api.inspectSkill("plans")));
  assert.equal(api.selectedSkillContent, "the plans");
  await act(() => api.inspectSkill("notes"));
  await during("POST retire", () => api.transitionSelectedSkill("retire"), async () => {
    await act(() => api.inspectSkill("plans"));
    failed = "GET skills";
  });
  assert.equal(api.selectedSkillContent, "the plans");
  await type("new plans");
  await act(() => api.saveSelectedSkill());
  assert.deepEqual(disk, { notes: "sent", plans: "new plans" });
});
