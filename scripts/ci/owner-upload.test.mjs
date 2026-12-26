// owner-upload.mjs: a stopped run goes on. Every test talks to a small local server inside this file that plays crates.io's
// publish route, its version API and its index, and refuses on purpose. The server is strict: it records every request that
// does not carry what crates.io's routes need (the token only on the publish call, the agent on every call, the content type
// of the upload) and every redirect it was not meant to see. Nothing reaches the real registry.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { CRATES_RATE_LIMIT_MAX_WAITS, sha } from "./upload.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const SCRIPT = path.join(HERE, "owner-upload.mjs");
const WORKFLOW = path.resolve(HERE, "../../.github/workflows/publish-crate-owner.yml");
const TOKEN = "tok-SECRET-owner-test-123";
const NAME = "demo-crate";
const VERSION = "1.0.0";
const KEY = `${NAME}@${VERSION}`;
const OWNER_AGENT = "rightkit-owner-approval";
const INDEX_AGENT = /^rightkit-publish /;
const JSON_HEADERS = { "content-type": "application/json" };
const OK_BODY = JSON.stringify({ warnings: { invalid_categories: [], invalid_badges: [], other: [] } });
const LOST_CHECKS = 6;
const LOST_PAUSE_MS = 10_000;
const READBACK_LOOKS = 8;

// The module must import without running its command line and must export ownerUpload.
async function load() {
  const mod = await import("./owner-upload.mjs").catch((error) => ({ importError: error.message }));
  assert.equal(mod.importError, undefined, "owner-upload.mjs imports without running its command line");
  assert.equal(typeof mod.ownerUpload, "function", "owner-upload.mjs exports ownerUpload");
  return mod;
}

// A packed crate as publish-owner leaves it: <out>/<name>.json naming the sealed archive, which holds <name>-<version>/.
// `toml` is what the packed Cargo.toml says; it differs from the record only when a test makes it differ.
function packCrate(out, { name = NAME, version = VERSION, toml = { name, version } } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "owner-test-"));
  const src = path.join(dir, "src", `${name}-${version}`);
  fs.mkdirSync(src, { recursive: true });
  fs.writeFileSync(path.join(src, "Cargo.toml"), `[package]\nname = "${toml.name}"\nversion = "${toml.version}"\n`);
  const archive = path.join(dir, `${name}-${version}.crate`);
  const made = spawnSync("tar", ["-czf", archive, "-C", path.join(dir, "src"), `${name}-${version}`], { encoding: "utf8" });
  assert.equal(made.status, 0, made.stderr);
  const record = { name, version, archive, sha256: sha("sha256", fs.readFileSync(archive)) };
  fs.writeFileSync(path.join(out, `${name}.json`), JSON.stringify(record));
  return record;
}

function pack(options) {
  const out = fs.mkdtempSync(path.join(os.tmpdir(), "owner-out-"));
  return { out, ...packCrate(out, options) };
}

function rewriteRecord(out, name, patch) {
  const file = path.join(out, `${name}.json`);
  fs.writeFileSync(file, JSON.stringify({ ...JSON.parse(fs.readFileSync(file, "utf8")), ...patch }));
}

// The package metadata cargo would give, read from the packed Cargo.toml. cargo itself is not run here.
const readMetadata = (inner) => {
  const toml = fs.readFileSync(path.join(inner, "Cargo.toml"), "utf8");
  return { packages: [{ name: /^name = "(.*)"$/m.exec(toml)?.[1], version: /^version = "(.*)"$/m.exec(toml)?.[1], readme: null }] };
};

// The registry. `onPut(attempt, state)` answers each publish with overrides of the default plan: store (true), cut (false: the
// connection closes after the store), status (200), body (OK_BODY), headers, indexSum (a checksum the index serves instead),
// apiSum (a checksum the version API serves instead). `versions` holds what the version API knows, `index` what the index
// lists, `api` overrides the version API's answer, `apiHook(n)` answers the n-th version API call (1-based) when it returns one.
async function registry(onPut = () => ({})) {
  const state = { versions: new Map(), index: new Map(), yanked: new Set(), uploads: [], puts: 0, apiGets: 0, indexGets: 0, api: null, apiHook: null, violations: [] };
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const url = new URL(req.url, "http://registry.test");
    const auth = req.headers.authorization;
    const agent = req.headers["user-agent"] ?? "";
    if (req.method === "PUT" && url.pathname === "/api/v1/crates/new") {
      state.puts += 1;
      if (auth !== TOKEN) state.violations.push("publish without the token");
      if (agent !== OWNER_AGENT) state.violations.push(`publish user-agent ${agent}`);
      if (req.headers["content-type"] !== "application/octet-stream") state.violations.push(`publish content-type ${req.headers["content-type"]}`);
      const body = Buffer.concat(chunks);
      let json;
      let crate;
      try {
        const jsonLength = body.readUInt32LE(0);
        json = JSON.parse(body.subarray(4, 4 + jsonLength).toString("utf8"));
        if (body.readUInt32LE(4 + jsonLength) !== body.length - 8 - jsonLength) state.violations.push("publish crate length does not match");
        crate = body.subarray(8 + jsonLength);
      } catch {
        state.violations.push("publish body is not the crates.io wire format");
        res.writeHead(400);
        res.end();
        return;
      }
      const plan = { store: true, cut: false, status: 200, body: OK_BODY, headers: {}, ...onPut(state.puts, state) };
      const key = `${json.name}@${json.vers}`;
      if (plan.store) {
        const checksum = sha("sha256", crate);
        state.uploads.push(checksum);
        state.versions.set(key, plan.apiSum ?? checksum);
        state.index.set(key, plan.indexSum ?? checksum);
      }
      if (plan.cut) { req.socket.destroy(); return; }
      res.writeHead(plan.status, { ...JSON_HEADERS, ...plan.headers });
      res.end(plan.body);
      return;
    }
    const api = /^\/api\/v1\/crates\/([^/]+)\/([^/]+)$/.exec(url.pathname);
    if (req.method === "GET" && api) {
      state.apiGets += 1;
      if (auth !== undefined) state.violations.push("the version API got an authorization header");
      if (agent !== OWNER_AGENT || req.headers.accept !== "application/json") state.violations.push(`version API headers: agent ${agent}`);
      const hooked = state.apiHook?.(state.apiGets);
      if (hooked) { res.writeHead(hooked.status, JSON_HEADERS); res.end(hooked.body); return; }
      if (state.api) { res.writeHead(state.api.status, JSON_HEADERS); res.end(state.api.body); return; }
      const checksum = state.versions.get(`${api[1]}@${api[2]}`);
      if (checksum === undefined) { res.writeHead(404, JSON_HEADERS); res.end(JSON.stringify({ errors: [{ detail: "Not Found" }] })); return; }
      res.writeHead(200, JSON_HEADERS);
      res.end(JSON.stringify({ version: { crate: api[1], num: api[2], checksum, yanked: state.yanked.has(`${api[1]}@${api[2]}`) } }));
      return;
    }
    if (req.method !== "GET") { state.violations.push(`${req.method} ${url.pathname} is not a read`); res.writeHead(405); res.end(); return; }
    state.indexGets += 1;
    if (auth !== undefined) state.violations.push("the index got an authorization header");
    if (!INDEX_AGENT.test(agent)) state.violations.push(`index user-agent ${agent}`);
    const name = url.pathname.split("/").pop();
    const lines = [...state.index].filter(([key]) => key.startsWith(`${name}@`)).map(([key, cksum]) => JSON.stringify({ name, vers: key.slice(name.length + 1), cksum }));
    res.writeHead(200, { "content-type": "text/plain" });
    res.end(lines.map((l) => `${l}\n`).join(""));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const url = `http://127.0.0.1:${server.address().port}`;
  return { url, state, close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }) };
}

// The registry is live for KEY with `checksum`, in the API, the index or both.
function publishedAt(reg, checksum, { api = true, index = true } = {}) {
  if (api) reg.state.versions.set(KEY, checksum);
  if (index) reg.state.index.set(KEY, checksum);
}

// Runs the upload against `reg` with no real pauses; `extra` overrides any of its values.
async function upload(reg, outDir, extra = {}) {
  const { ownerUpload } = await load();
  return ownerUpload({ outDir, crates: [NAME], token: TOKEN, registry: reg.url, readMetadata, readbackPause: 0, wait: async () => {}, log() {}, ...extra });
}

const clean = (reg) => assert.deepEqual(reg.state.violations, [], "every request carried what crates.io's routes need");
const inWhen = (ms) => new Date(Date.now() + ms).toUTCString();

test("(a) a version the API and the index report live with the same checksum is done, and nothing is sent", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  publishedAt(reg, packed.sha256);
  const lines = [];
  const [row] = await upload(reg, packed.out, { log: (l) => lines.push(l) });
  assert.equal(row.outcome, "already-live");
  assert.equal(reg.state.puts, 0, "no upload is sent");
  assert.ok(reg.state.apiGets >= 1, "the registry's own version API is asked");
  assert.equal(reg.state.indexGets, 0, "a version the API shows live is done without the index");
  assert.match(lines.join("\n"), /already live with the same checksum .*nothing sent/);
  clean(reg);
});

test("(a2) already live in the API but not yet in the index is done: the index is a CDN copy and is not waited for", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  publishedAt(reg, packed.sha256, { index: false });
  const [row] = await upload(reg, packed.out);
  assert.equal(row.outcome, "already-live");
  assert.equal(reg.state.puts, 0, "no upload is sent");
  assert.equal(reg.state.indexGets, 0, "the index was not read");
  clean(reg);
});

test("(a3) already live, and the index serves another checksum for it, is done on the API's answer: nothing is sent", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  const other = sha("sha256", Buffer.from("other bytes"));
  publishedAt(reg, packed.sha256);
  reg.state.index.set(KEY, other);
  const [row] = await upload(reg, packed.out);
  assert.equal(row.outcome, "already-live");
  assert.equal(reg.state.puts, 0, "no upload is sent");
  assert.equal(reg.state.indexGets, 0, "the index was not read");
});

test("(b) a version live with another checksum is refused, and both checksums are named", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  const other = sha("sha256", Buffer.from("other bytes"));
  reg.state.versions.set(KEY, other);
  await assert.rejects(
    upload(reg, packed.out),
    (error) => error.message.includes(other) && error.message.includes(packed.sha256),
  );
  assert.equal(reg.state.puts, 0, "no upload is sent");
});

test("(c) a 429 that names a time is waited out and the upload goes on; a 429 without a time or past the limit stops the run", async (t) => {
  const limited = (ms) => ({ status: 429, store: false, body: JSON.stringify({ errors: [{ detail: `You have published too many crates. Please try again after ${inWhen(ms)} and see the docs.` }] }) });
  const packed = pack();

  const once = await registry((attempt) => (attempt === 1 ? limited(60_000) : {}));
  t.after(once.close);
  const waits = [];
  const lines = [];
  const [row] = await upload(once, packed.out, { wait: async (ms) => { waits.push(ms); }, log: (l) => lines.push(l) });
  assert.equal(row.outcome, "published");
  assert.equal(once.state.puts, 2, "the same upload is sent again after the wait");
  assert.equal(waits.length, 1);
  assert.ok(waits[0] >= 63_000 && waits[0] <= 65_000, `waited ${waits[0]} ms: the time it names, a little over a minute, plus the 5 s margin`);
  assert.match(lines.join("\n"), new RegExp(`waiting 6[345] s as it asks, then going on \\(1/${CRATES_RATE_LIMIT_MAX_WAITS}\\)`));
  clean(once);

  const bare = await registry(() => ({ status: 429, store: false, body: JSON.stringify({ errors: [{ detail: "slow down" }] }) }));
  t.after(bare.close);
  const bareWaits = [];
  await assert.rejects(upload(bare, packed.out, { wait: async (ms) => { bareWaits.push(ms); } }), (error) => /still answers 429 after 0 waits/.test(error.message));
  assert.equal(bareWaits.length, 0, "a 429 that names no time is not waited for");
  assert.equal(bare.state.puts, 1);

  const always = await registry(() => limited(60_000));
  t.after(always.close);
  const longWaits = [];
  await assert.rejects(
    upload(always, packed.out, { wait: async (ms) => { longWaits.push(ms); } }),
    (error) => /later run goes on from here/.test(error.message),
  );
  assert.equal(longWaits.length, CRATES_RATE_LIMIT_MAX_WAITS, "waits stop at the limit");
  assert.equal(always.state.puts, CRATES_RATE_LIMIT_MAX_WAITS + 1);
});

test("(d) an upload whose answer was lost is confirmed by the API and never sent again blindly", async (t) => {
  const packed = pack();

  const accepted = await registry(() => ({ cut: true }));
  t.after(accepted.close);
  const [row] = await upload(accepted, packed.out);
  assert.equal(row.outcome, "published-after-lost-answer");
  assert.equal(accepted.state.puts, 1, "the upload was sent once");
  assert.equal(accepted.state.apiGets, 2, "one check before the upload, one after the lost answer");
  assert.equal(accepted.state.indexGets, 1, "the index is asked once, before the upload; the lost answer is asked of the version API");
  clean(accepted);

  const lost = await registry(() => ({ cut: true, store: false }));
  t.after(lost.close);
  const waits = [];
  await assert.rejects(upload(lost, packed.out, { wait: async (ms) => { waits.push(ms); } }), (error) => /nothing sent again/.test(error.message));
  assert.equal(lost.state.puts, 1, "no second upload when the registry does not show the version");
  assert.equal(lost.state.apiGets, 1 + LOST_CHECKS, "one check before the upload, six after the lost answer");
  assert.deepEqual(waits, Array(LOST_CHECKS - 1).fill(LOST_PAUSE_MS), "five pauses of 10 s between the six checks");
});

test("(d2) a version that shows live at a later check after a lost answer is published, after the checks it took", async (t) => {
  const packed = pack();
  const late = await registry(() => ({ cut: true, store: false }));
  t.after(late.close);
  const waits = [];
  const lines = [];
  const [row] = await upload(late, packed.out, {
    log: (l) => lines.push(l),
    wait: async (ms) => {
      waits.push(ms);
      if (waits.length === 2) publishedAt(late, packed.sha256);
    },
  });
  assert.equal(row.outcome, "published-after-lost-answer");
  assert.equal(waits.length, 2, "two pauses, live at the third check");
  assert.equal(late.state.apiGets, 4, "one check before the upload, three after the lost answer");
  assert.match(lines.join("\n"), /the registry shows it live with the same checksum, counted as published/);
  // The lost answer is named by its message alone: not by the error's class and text ("TypeError: ...").
  assert.doesNotMatch(lines.join("\n"), /Error: /, "the reason is the message of the lost answer");
});

test("(d6) a lost answer, then live with the same checksum in the API while the index serves another: the version API decides, so it is counted", async (t) => {
  const packed = pack();
  const other = sha("sha256", Buffer.from("index bytes"));
  const reg = await registry(() => ({ cut: true, store: false }));
  t.after(reg.close);
  let pauses = 0;
  const [row] = await upload(reg, packed.out, {
    wait: async () => {
      pauses += 1;
      if (pauses === 1) {
        publishedAt(reg, packed.sha256, { index: false });
        reg.state.index.set(KEY, other);
      }
    },
  });
  assert.equal(row.outcome, "published-after-lost-answer");
  assert.equal(reg.state.indexGets, 1, "the index was not read after the lost answer");
  assert.equal(reg.state.puts, 1, "no second upload");
});

test("(d8) an accepted upload the version API does not show is red after READBACK_LOOKS looks, and names what to check", async (t) => {
  const packed = pack();
  const reg = await registry(() => ({ store: false }));
  t.after(reg.close);
  const waits = [];
  await assert.rejects(
    upload(reg, packed.out, { wait: async (ms) => { waits.push(ms); } }),
    (error) => /demo-crate@1\.0\.0 is not on crates\.io after publishing: the version API did not show it in 8 looks/.test(error.message) && /crates\.io\/crates\/demo-crate\/1\.0\.0/.test(error.message),
  );
  assert.equal(reg.state.puts, 1, "the upload was sent once");
  assert.equal(reg.state.apiGets, 1 + READBACK_LOOKS, "one check before the upload, then one look per readback look");
  assert.equal(waits.length, READBACK_LOOKS - 1, "a pause between the looks, none after the last");
  clean(reg);
});

test("(d9) a readback look that gets a 5xx or a 404 is waited out; a 429 is waited for the time it names; a readback of another version or yanked is refused", async (t) => {
  const packed = pack();
  const flaky = await registry();
  t.after(flaky.close);
  flaky.state.apiHook = (n) => (n === 2 ? { status: 503, body: "busy" } : n === 3 ? { status: 404, body: "{}" } : null);
  const waits = [];
  const [row] = await upload(flaky, packed.out, { wait: async (ms) => { waits.push(ms); } });
  assert.equal(row.outcome, "published");
  assert.equal(flaky.state.apiGets, 4, "the 5xx and the 404 were each looked past");
  assert.equal(waits.length, 2, "one pause after each of the two looks that got no version");
  clean(flaky);

  const limited = await registry();
  t.after(limited.close);
  limited.state.apiHook = (n) => (n === 2 ? { status: 429, body: JSON.stringify({ errors: [{ detail: `try again after ${inWhen(60_000)}` }] }) } : null);
  const limitWaits = [];
  const [limitedRow] = await upload(limited, packed.out, { wait: async (ms) => { limitWaits.push(ms); } });
  assert.equal(limitedRow.outcome, "published");
  assert.equal(limitWaits.length, 1, "the readback waited once for the time the 429 named");
  assert.ok(limitWaits[0] >= 63_000 && limitWaits[0] <= 65_000, `waited ${limitWaits[0]} ms`);
  clean(limited);

  const otherNum = await registry();
  t.after(otherNum.close);
  otherNum.state.apiHook = (n) => (n === 2 ? { status: 200, body: JSON.stringify({ version: { crate: NAME, num: "9.9.9", checksum: packed.sha256, yanked: false } }) } : null);
  await assert.rejects(upload(otherNum, packed.out), (error) => /names 9\.9\.9 for demo-crate@1\.0\.0/.test(error.message));
  assert.equal(otherNum.state.puts, 1, "no second upload");
  clean(otherNum);

  const yankedAtReadback = await registry();
  t.after(yankedAtReadback.close);
  yankedAtReadback.state.apiHook = (n) => (n === 2 ? { status: 200, body: JSON.stringify({ version: { crate: NAME, num: VERSION, checksum: packed.sha256, yanked: true } }) } : null);
  await assert.rejects(upload(yankedAtReadback, packed.out), (error) => /live but yanked/.test(error.message));
  assert.equal(yankedAtReadback.state.puts, 1, "no second upload");
  clean(yankedAtReadback);
});

test("(d7) the version lookup does not follow a redirect: a redirect is refused, and nothing is sent", async (t) => {
  const packed = pack();
  let elsewhere = 0;
  const server = http.createServer((req, res) => {
    if (req.url.startsWith("/api/v1/crates/")) { res.writeHead(302, { location: "/elsewhere" }); res.end(); return; }
    if (req.url === "/elsewhere") {
      elsewhere += 1;
      res.writeHead(200, JSON_HEADERS);
      res.end(JSON.stringify({ version: { crate: NAME, num: VERSION, checksum: packed.sha256, yanked: false } }));
      return;
    }
    res.writeHead(404);
    res.end();
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }));
  await assert.rejects(upload({ url: `http://127.0.0.1:${server.address().port}` }, packed.out));
  assert.equal(elsewhere, 0, "the redirect was not followed");
});


test("(d3) a lost answer followed by live with ANOTHER checksum is refused, and both checksums are named", async (t) => {
  const packed = pack();
  const other = sha("sha256", Buffer.from("other bytes"));
  const reg = await registry(() => {
    publishedAt(reg, other);
    return { cut: true, store: false };
  });
  t.after(reg.close);
  await assert.rejects(upload(reg, packed.out), (error) => /refusing to publish/.test(error.message) && error.message.includes(other) && error.message.includes(packed.sha256));
  assert.equal(reg.state.puts, 1, "no second upload");
});

test("(d4) an accepted upload whose 200 answer cannot be read is a lost answer, not a refusal", async (t) => {
  const packed = pack();
  const garbled = await registry(() => ({ status: 200, body: "<html>gateway</html>", headers: { "content-type": "text/html" } }));
  t.after(garbled.close);
  const lines = [];
  const [row] = await upload(garbled, packed.out, { log: (l) => lines.push(l) });
  assert.equal(row.outcome, "published-after-lost-answer");
  assert.equal(garbled.state.puts, 1, "the upload was sent once");
  assert.match(lines.join("\n"), /could not be read; the registry shows it live/);
  assert.equal(garbled.state.apiGets, 2, "one check before the upload, one after the lost answer");
  clean(garbled);

  const silent = await registry(() => ({ status: 200, body: "<html>gateway</html>", store: false, headers: { "content-type": "text/html" } }));
  t.after(silent.close);
  await assert.rejects(upload(silent, packed.out), (error) => /nothing sent again/.test(error.message) && !/refused/.test(error.message));
  assert.equal(silent.state.puts, 1, "no second upload");
});

test("(d5) the upload's 200 answer is read back from the version API: a wrong checksum there is red", async (t) => {
  const packed = pack();
  const other = sha("sha256", Buffer.from("other bytes"));
  const reg = await registry(() => ({ apiSum: other }));
  t.after(reg.close);
  await assert.rejects(upload(reg, packed.out), (error) => error.message.includes(other) && error.message.includes(packed.sha256));
  assert.equal(reg.state.puts, 1);
  assert.equal(reg.state.apiGets, 2, "the version API was read back after the upload");
});

test("(e) a registry address on the command line or in the environment is refused; the publishing command sets none", () => {
  const base = { PATH: process.env.PATH, HOME: process.env.HOME, CARGO_REGISTRY_TOKEN: TOKEN };
  const onArgs = spawnSync(process.execPath, [SCRIPT, "--registry", "http://127.0.0.1:9", "/nonexistent-owner-out", NAME], { encoding: "utf8", env: base });
  assert.equal(onArgs.status, 2);
  assert.match(onArgs.stderr, /refus/i, "a registry address on the command line is refused");
  const inEnv = spawnSync(process.execPath, [SCRIPT, "/nonexistent-owner-out", NAME], { encoding: "utf8", env: { ...base, RK_CRATES_REGISTRY: "http://127.0.0.1:9" } });
  assert.equal(inEnv.status, 2);
  assert.match(inEnv.stderr, /refus/i, "a registry address in the environment is refused");
  const line = fs.readFileSync(WORKFLOW, "utf8").split("\n").find((l) => l.includes("owner-upload.mjs")) ?? "";
  assert.notEqual(line, "", "the publishing workflow runs owner-upload.mjs");
  assert.doesNotMatch(line, /--registry|RK_CRATES_REGISTRY|:\/\//, "the publishing command sets no address");
});

test("(e2) an address given without \"--\" is refused with exit 2, before anything is read", () => {
  const packed = pack();
  const bare = spawnSync(process.execPath, [SCRIPT, "http://127.0.0.1:9", packed.out, NAME], { encoding: "utf8", env: { PATH: process.env.PATH, HOME: process.env.HOME, CARGO_REGISTRY_TOKEN: TOKEN } });
  assert.equal(bare.status, 2);
  assert.match(bare.stderr, /refused/);
});

test("(e3) the command line: a missing token, folder or crate is usage with exit 2; a refusal is exit 1 with its message", () => {
  const packed = pack();
  const cli = (args, env = {}) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8", env: { PATH: process.env.PATH, HOME: process.env.HOME, ...env } });
  const token = { CARGO_REGISTRY_TOKEN: TOKEN };
  for (const [label, result] of [
    ["token", cli([packed.out, NAME])],
    ["folder", cli([], token)],
    ["crate", cli([packed.out], token)],
  ]) {
    assert.equal(result.status, 2, `missing ${label} exits 2`);
    assert.match(result.stderr, /usage: owner-upload\.mjs/, `missing ${label} prints usage`);
  }

  fs.appendFileSync(packed.archive, "tampered");
  const refused = cli([packed.out, NAME], token);
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /archive changed since it was packaged and checked/);
  assert.ok(!refused.stdout.includes(TOKEN) && !refused.stderr.includes(TOKEN), "the refusal holds no key");
});

test("(f) the key appears in no output and no error text", async (t) => {
  const packed = pack();
  const echoed = await registry(() => ({ status: 403, store: false, body: JSON.stringify({ errors: [{ detail: `bad token ${TOKEN}` }] }) }));
  t.after(echoed.close);
  const output = [];
  await assert.rejects(
    upload(echoed, packed.out, { log: (l) => output.push(l) }),
    (error) => {
      assert.match(error.message, /crates\.io refused/, "the refusal is the one under test");
      assert.ok(!error.message.includes(TOKEN), "the error text holds no key");
      return true;
    },
  );
  assert.ok(!output.join("\n").includes(TOKEN), "the log holds no key");

  const limited = await registry(() => ({ status: 429, store: false, body: JSON.stringify({ errors: [{ detail: `${TOKEN} try again after ${inWhen(60 * 60_000)}` }] }) }));
  t.after(limited.close);
  const waitLog = [];
  await assert.rejects(
    upload(limited, packed.out, { log: (l) => waitLog.push(l) }),
    (error) => !error.message.includes(TOKEN),
  );
  assert.ok(!waitLog.join("\n").includes(TOKEN), "the wait log holds no key");
});

test("(g) an answer 200 with errors in it, and a non-2xx without errors, are refused and nothing is sent again", async (t) => {
  const packed = pack();
  const errors200 = await registry(() => ({ status: 200, store: false, body: JSON.stringify({ errors: [{ detail: "name taken" }] }) }));
  t.after(errors200.close);
  await assert.rejects(upload(errors200, packed.out), (error) => /crates\.io refused demo-crate@1\.0\.0: HTTP 200 name taken/.test(error.message));
  assert.equal(errors200.state.puts, 1);

  const bare500 = await registry(() => ({ status: 500, store: false, body: "{}" }));
  t.after(bare500.close);
  await assert.rejects(upload(bare500, packed.out), (error) => /crates\.io refused demo-crate@1\.0\.0: HTTP 500/.test(error.message));
  assert.equal(bare500.state.puts, 1);
  clean(bare500);
});

test("(h) the version API answering 500, or 200 with an odd body, is refused and nothing is sent", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  reg.state.api = { status: 500, body: "oops" };
  await assert.rejects(upload(reg, packed.out), (error) => /HTTP 500 from the crates\.io version API/.test(error.message));
  for (const body of ["not json", '{"version":{}}', "[]"]) {
    reg.state.api = { status: 200, body };
    await assert.rejects(upload(reg, packed.out), (error) => /not read as a version/.test(error.message), body);
  }
  assert.equal(reg.state.puts, 0, "no upload is sent");
  assert.equal(reg.state.apiGets, 4);
});

test("(i) the index lists the version but the API does not: refused, and nothing is sent", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  reg.state.index.set(KEY, packed.sha256);
  await assert.rejects(upload(reg, packed.out), (error) => /lists demo-crate@1\.0\.0 but the version API does not/.test(error.message));
  assert.equal(reg.state.puts, 0, "no upload is sent");
});

test("(j) the archive changed after it was recorded, or damaged, is refused and nothing is sent", async (t) => {
  const changed = pack();
  const changedReg = await registry();
  t.after(changedReg.close);
  fs.appendFileSync(changed.archive, "tampered");
  await assert.rejects(upload(changedReg, changed.out), (error) => /archive changed since it was packaged and checked/.test(error.message));
  assert.equal(changedReg.state.puts + changedReg.state.apiGets + changedReg.state.indexGets, 0, "nothing is sent or read");

  const damaged = pack();
  const damagedReg = await registry();
  t.after(damagedReg.close);
  const junk = Buffer.from("not a gzip tar");
  fs.writeFileSync(damaged.archive, junk);
  rewriteRecord(damaged.out, NAME, { sha256: sha("sha256", junk) });
  await assert.rejects(upload(damagedReg, damaged.out), (error) => /cannot unpack/.test(error.message));
  assert.equal(damagedReg.state.puts, 0, "no upload is sent");
});

test("(k) a record naming another version or crate than the packed Cargo.toml is refused, and nothing is sent", async (t) => {
  const versionOut = fs.mkdtempSync(path.join(os.tmpdir(), "owner-out-"));
  packCrate(versionOut, { toml: { name: NAME, version: "1.0.1" } });
  const reg = await registry();
  t.after(reg.close);
  await assert.rejects(upload(reg, versionOut), (error) => /packaged Cargo\.toml does not describe demo-crate@1\.0\.0/.test(error.message));

  const crateOut = fs.mkdtempSync(path.join(os.tmpdir(), "owner-out-"));
  packCrate(crateOut, { toml: { name: "other-crate", version: VERSION } });
  await assert.rejects(upload(reg, crateOut), (error) => /packaged Cargo\.toml does not describe demo-crate@1\.0\.0/.test(error.message));
  assert.equal(reg.state.puts, 0, "no upload is sent");
});

test("(l) a successful run reads the index back: the checksum it serves is checked against the archive", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  const lines = [];
  const [row] = await upload(reg, packed.out, { log: (l) => lines.push(l) });
  assert.equal(row.outcome, "published");
  assert.deepEqual(reg.state.uploads, [packed.sha256], "the uploaded bytes are the packed archive");
  assert.equal(reg.state.apiGets, 2, "the version API is asked before the upload and read back after it");
  assert.equal(reg.state.indexGets, 1, "the index is asked once, before the upload");
  assert.match(lines.join("\n"), /demo-crate@1\.0\.0 published; the version API serves the checked archive's checksum/);
  clean(reg);
});

test("(m) two crates of which the second is refused: the first is reported published, and the run is red", async (t) => {
  const out = fs.mkdtempSync(path.join(os.tmpdir(), "owner-out-"));
  packCrate(out, { name: "demo-first" });
  packCrate(out, { name: "demo-second" });
  const reg = await registry((attempt) => (attempt === 2 ? { status: 403, store: false, body: JSON.stringify({ errors: [{ detail: "forbidden" }] }) } : {}));
  t.after(reg.close);
  const lines = [];
  await assert.rejects(upload(reg, out, { crates: ["demo-first", "demo-second"], log: (l) => lines.push(l) }), (error) => /crates\.io refused demo-second@1\.0\.0: HTTP 403 forbidden/.test(error.message));
  assert.match(lines.join("\n"), /demo-first@1\.0\.0 published; the version API serves the checked archive's checksum/);
  assert.equal(reg.state.puts, 2);
});

test("(n) the token is in no child process's environment: the tar that unpacks the archive sees none", { skip: process.platform === "win32" && "the recording tar is a shell script, which Windows does not start" }, async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  const bin = fs.mkdtempSync(path.join(os.tmpdir(), "owner-bin-"));
  t.after(() => fs.rmSync(bin, { recursive: true, force: true }));
  const realTar = spawnSync("/bin/sh", ["-c", "command -v tar"], { encoding: "utf8" }).stdout.trim();
  const seen = path.join(bin, "env.txt");
  fs.writeFileSync(path.join(bin, "tar"), `#!/bin/sh\nenv > "${seen}"\nexec "${realTar}" "$@"\n`, { mode: 0o755 });
  const oldPath = process.env.PATH;
  const oldToken = process.env.CARGO_REGISTRY_TOKEN;
  process.env.PATH = `${bin}${path.delimiter}${oldPath}`;
  process.env.CARGO_REGISTRY_TOKEN = TOKEN;
  t.after(() => {
    process.env.PATH = oldPath;
    if (oldToken === undefined) delete process.env.CARGO_REGISTRY_TOKEN; else process.env.CARGO_REGISTRY_TOKEN = oldToken;
  });
  const [row] = await upload(reg, packed.out);
  assert.equal(row.outcome, "published");
  const env = fs.readFileSync(seen, "utf8");
  assert.ok(env.includes("PATH="), "the wrapper that records the environment ran");
  assert.ok(!env.includes(TOKEN), "the key is in no child environment");
  assert.doesNotMatch(env, /^CARGO_REGISTRY_TOKEN=/m);
});

test("(o) a redirect on the publish is not followed: the token goes nowhere else", async (t) => {
  const packed = pack();
  const elsewhere = await registry();
  t.after(elsewhere.close);
  const reg = await registry(() => ({ status: 307, store: false, headers: { location: `${elsewhere.url}/api/v1/crates/new` } }));
  t.after(reg.close);
  await assert.rejects(upload(reg, packed.out), (error) => /nothing sent again/.test(error.message));
  assert.equal(elsewhere.state.puts, 0, "the redirect target received nothing");
  assert.equal(reg.state.puts, 1, "the publish was sent once, to the registry");
});

test("(p) a version live with the same checksum but yanked is refused with the words live but yanked, not counted as done, and nothing is sent", async (t) => {
  const packed = pack();
  const reg = await registry();
  t.after(reg.close);
  publishedAt(reg, packed.sha256);
  reg.state.yanked.add(KEY);
  await assert.rejects(upload(reg, packed.out), (error) => /live but yanked/.test(error.message) && error.message.includes(packed.sha256));
  assert.equal(reg.state.puts, 0, "no upload is sent");
  clean(reg);
});
