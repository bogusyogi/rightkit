import { beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import "@rightkit/agent-ui-web/offlineShell.js";

const ORIGIN = "https://app.example";
let stores;
let listeners;
let network;
let requested;
const PAGE = `<link rel="stylesheet" href="/assets/index-1a.css"><link rel="icon" href="https://cdn.example/assets/i.svg">
<a href="/sessions">Sessions</a><script type="module" src="/assets/index-1a.js"></script>`;

function store(name) {
  if (!stores.has(name)) stores.set(name, new Map());
  const rows = stores.get(name);
  return {
    addAll: async (paths) => paths.forEach((path) => rows.set(ORIGIN + path, new Response(path === "/index.html" ? PAGE : `shell ${path}`))),
    match: async (path) => rows.get(ORIGIN + path)?.clone(),
    put: async (request, response) => rows.set(request.url, response),
  };
}

beforeEach(() => {
  stores = new Map();
  listeners = {};
  requested = [];
  network = () => new Response("fresh");
  globalThis.serveOfflineShell(
    { cache: "shell-2", shell: ["/", "/index.html"], fallback: "/index.html", assets: ["/assets/"] },
    {
      addEventListener: (type, listener) => (listeners[type] = listener),
      skipWaiting: async () => {},
      clients: { claim: async () => {} },
      location: { origin: ORIGIN },
      fetch: async (request) => {
        requested.push(request.url);
        return network();
      },
      caches: {
        open: async (name) => store(name),
        keys: async () => [...stores.keys()],
        delete: async (name) => stores.delete(name),
        match: async (request, { cacheName } = {}) => {
          const url = typeof request === "string" ? ORIGIN + request : request.url;
          for (const [name, rows] of stores) {
            if ((cacheName ?? name) === name && rows.has(url)) return rows.get(url).clone();
          }
        },
      },
    },
  );
});

async function dispatch(type) {
  let done;
  listeners[type]({ waitUntil: (promise) => (done = promise) });
  await done;
}

async function get(path, options = {}) {
  let answer;
  const request = { url: path.startsWith("/") ? ORIGIN + path : path, method: "GET", mode: "cors", ...options };
  listeners.fetch({ request, respondWith: (promise) => (answer = promise) });
  const response = await answer;
  await new Promise((resolve) => setImmediate(resolve));
  return { taken: answer !== undefined, response };
}

const kept = () => [...stores.values()].flatMap((rows) => [...rows.keys()]);

test("a daemon call is never answered by the worker nor kept", async () => {
  await dispatch("install");
  const before = kept();
  for (const path of ["/sessions", "/sessions/s1/events?after=0", "/commands", "/remote/telegram/status", "/a-route-added-later"]) {
    assert.equal((await get(path)).taken, false, path);
  }
  assert.deepEqual(kept(), before);
});

test("other origins and other methods are left alone", async () => {
  assert.equal((await get("https://daemon.example/assets/app.js")).taken, false);
  assert.equal((await get("/assets/app.js", { method: "POST" })).taken, false);
});

test("an asset is fetched once and then kept", async () => {
  assert.equal(await (await get("/assets/app.js")).response.text(), "fresh");
  await get("/assets/app.js");
  assert.deepEqual(requested, [`${ORIGIN}/assets/app.js`]);
});

test("a failed answer for an asset is not kept", async () => {
  network = () => new Response("gone", { status: 404 });
  await get("/assets/app.js");
  assert.deepEqual(kept(), []);
});

test("a navigation goes to the network, is not kept, and falls back to the shell offline", async () => {
  await dispatch("install");
  const before = kept();
  assert.equal(await (await get("/sessions/s1", { mode: "navigate" })).response.text(), "fresh");
  assert.deepEqual(kept(), before);
  network = () => {
    throw new TypeError("offline");
  };
  assert.equal(await (await get("/", { mode: "navigate" })).response.text(), PAGE);
});

test("installing keeps the static files the fallback page names, and nothing else it links to", async () => {
  await dispatch("install");
  const paths = ["/", "/index.html", "/assets/index-1a.css", "/assets/index-1a.js"];
  assert.deepEqual(kept(), paths.map((path) => ORIGIN + path));
});

test("a new store name drops what the older worker kept", async () => {
  store("shell-1");
  await dispatch("install");
  await dispatch("activate");
  assert.deepEqual([...stores.keys()], ["shell-2"]);
});

test("the host page's own stores are neither dropped nor read", async () => {
  for (const name of ["pictures", "shell-data"]) store(name);
  await store("other-1").put({ url: `${ORIGIN}/assets/app.js` }, new Response("not ours"));
  await dispatch("activate");
  assert.deepEqual([...stores.keys()], ["pictures", "shell-data", "other-1"]);
  assert.equal(await (await get("/assets/app.js")).response.text(), "fresh");
});
