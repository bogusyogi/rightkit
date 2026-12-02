import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { coldRunApprovalFile, openClassAHistory, openClassBHistory } from "./class-a-cache-history.mjs";

function location(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "class-a-history-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return { storeDir: path.join(root, "cache"), historyRoot: path.join(root, "history") };
}

function fingerprint(id, input) {
  const key = createHash("sha256").update(id + input).digest("hex");
  return { id, key, failureKey: createHash("sha256").update(key + "fail").digest("hex"), inputs: input, toolVersion: "v1", environment: "env1" };
}

test("prior verified results independently determine warm, changed, reverted & missing-store forecasts", (t) => {
  const dirs = location(t);
  const cold = openClassAHistory(dirs);
  const first = fingerprint("license", "source-a");
  const changed = fingerprint("license", "source-b");
  const red = fingerprint("secret-scan", "source-a");
  assert.deepEqual(cold.forecast([first, red]).map((r) => r.expected), ["run", "run"]);
  cold.record({ fingerprints: [first, red], mismatches: [], retained: [{ id: first.id, key: first.key, status: "pass" }, { id: red.id, key: red.failureKey, status: "fail" }] });
  const warm = openClassAHistory(dirs);
  assert.deepEqual(warm.forecast([first, red]).map((r) => [r.expected, r.status]), [["hit", "pass"], ["hit", "fail"]]);
  assert.equal(warm.forecast([changed])[0].expected, "run");
  warm.record({ fingerprints: [changed], mismatches: [], retained: [{ id: changed.id, key: changed.key, status: "pass" }] });
  fs.rmdirSync(dirs.storeDir);
  assert.deepEqual(openClassAHistory(dirs).forecast([first, changed]).map((r) => r.expected), ["hit", "hit"]);
});

// 2026-12-02 RustRight c6a66a4e: history recorded by gate ffaac02c, read by gate 9f456ad9, whose cargo-deny key names the
// cargo version instead of the broker protocol: RK_CACHE_DIVERGENCE refused the run although no input changed.
test("a key that drifted with unchanged inputs is a divergence under the gate scheme that recorded it, and a miss under another", (t) => {
  const dirs = location(t);
  const recorded = fingerprint("cargo-deny", "source-a");
  const older = openClassAHistory({ ...dirs, keyScheme: "older-gate" });
  older.record({ fingerprints: [recorded], mismatches: [], retained: [{ id: recorded.id, key: recorded.key, status: "pass" }] });
  const drifted = { ...recorded, key: createHash("sha256").update("new scheme").digest("hex"), toolVersion: "cargo 1.99.1" };
  const sameScheme = openClassAHistory({ ...dirs, keyScheme: "older-gate" }).forecast([drifted])[0];
  assert.equal(sameScheme.expected, "hit");
  assert.ok(sameScheme.unexpectedDrift?.tool, "the same gate cannot explain its own key: a divergence");
  const newer = openClassAHistory({ ...dirs, keyScheme: "newer-gate" });
  const otherScheme = newer.forecast([drifted])[0];
  assert.equal(otherScheme.expected, "run");
  assert.match(otherScheme.reason, /key scheme changed: recorded by gate key scheme older-gate, this gate is newer-gate/);
  newer.record({ fingerprints: [drifted], mismatches: [], retained: [{ id: drifted.id, key: drifted.key, status: "pass" }] });
  assert.equal(openClassAHistory({ ...dirs, keyScheme: "newer-gate" }).forecast([drifted])[0].expected, "hit", "the run records it under the new scheme");
});

test("a cache with no history is set aside and restarted by the gate itself, once, in the same place; corrupted history still refuses", (t) => {
  const dirs = location(t);
  fs.mkdirSync(dirs.storeDir);
  fs.writeFileSync(path.join(dirs.storeDir, "old-result.json"), JSON.stringify({ status: "pass" }));
  const notes = [];
  const restarted = openClassAHistory({ ...dirs, onRestart: (n) => notes.push(n) });
  assert.equal(notes.length, 1); assert.equal(notes[0].store, path.resolve(dirs.storeDir)); assert.match(notes[0].reason, /no history/);
  assert.ok(notes[0].storeAside.startsWith(path.resolve(dirs.storeDir) + ".set-aside-"));
  assert.equal(JSON.parse(fs.readFileSync(path.join(notes[0].storeAside, "old-result.json"), "utf8")).status, "pass");
  assert.deepEqual(fs.readdirSync(dirs.storeDir), []);
  const row = fingerprint("restarted", "source-a");
  assert.equal(restarted.forecast([row])[0].expected, "run");
  restarted.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  const again = []; const warm = openClassAHistory({ ...dirs, onRestart: (n) => again.push(n) });
  assert.equal(warm.forecast([row])[0].expected, "hit"); assert.equal(again.length, 0, "a store with its history is not restarted");
  fs.rmSync(notes[0].storeAside, { recursive: true, force: true });
  const history = warm;
  fs.writeFileSync(history.file, JSON.stringify({ body: "{}", sha256: "invalid" }));
  assert.throws(() => openClassAHistory(dirs), /checksum/);
});

test("L3/NN-12: a store 0.6.94 still shares is never set aside: schema-3 history starts beside the legacy history and the store keeps its files", (t) => {
  const dirs = location(t);
  const store = path.resolve(dirs.storeDir);
  const namespace = createHash("sha256").update(process.platform === "win32" ? store.toLowerCase() : store).digest("hex");
  fs.mkdirSync(dirs.storeDir);
  fs.writeFileSync(path.join(dirs.storeDir, "legacy-result.json"), JSON.stringify({ status: "pass" }));
  fs.mkdirSync(dirs.historyRoot, { recursive: true });
  const legacy = path.join(dirs.historyRoot, namespace + ".json");
  fs.writeFileSync(legacy, "legacy 0.6.94 history, left exactly as it is");
  for (const open of [openClassAHistory, openClassBHistory]) {
    const notes = [];
    const history = open({ ...dirs, onRestart: (n) => notes.push(n) });
    assert.deepEqual(notes, [], "nothing was restarted");
    assert.equal(path.basename(history.file), namespace + ".schema4.json");
    assert.ok(fs.existsSync(history.file));
    assert.deepEqual(fs.readdirSync(dirs.storeDir), ["legacy-result.json"], "the shared store was not renamed or emptied");
    assert.deepEqual(fs.readdirSync(path.dirname(dirs.storeDir)).filter((n) => n.includes("set-aside")), [], "no set-aside copy exists");
    assert.equal(fs.readFileSync(legacy, "utf8"), "legacy 0.6.94 history, left exactly as it is");
  }
  const row = fingerprint("coexisting", "source-a");
  const first = openClassAHistory(dirs);
  assert.equal(first.forecast([row])[0].expected, "run");
  first.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  assert.equal(openClassAHistory(dirs).forecast([row])[0].expected, "hit");
});

test("concurrent scoped runs retain both records & refusal cannot change history", (t) => {
  const dirs = location(t);
  const a = openClassAHistory(dirs);
  const b = openClassAHistory(dirs);
  for (const [history, name] of [[a, "one"], [b, "two"]]) {
    const row = fingerprint(name, "v1");
    history.record({ fingerprints: [row], retained: [{ id: name, status: "pass", key: row.key }], mismatches: [] });
  }
  assert.throws(() => b.record({ mismatches: ["unexpected miss"] }), /refused/);
  assert.deepEqual(openClassAHistory(dirs).forecast(["one", "two"].map((id) => fingerprint(id, "v1"))).map((r) => r.expected), ["hit", "hit"]);
});

test("first-use store seals independent Class A & B histories in one file", (t) => {
  const dirs = location(t);
  const a = openClassAHistory(dirs);
  const b = openClassBHistory(dirs);
  assert.equal(a.file, b.file);
  const row = fingerprint("group:shared", "source-a");
  a.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  assert.equal(openClassAHistory(dirs).forecast([row])[0].expected, "hit");
  assert.equal(b.forecast([row])[0].expected, "run");
  b.record({ fingerprints: [row], retained: [{ id: row.id, key: row.failureKey, status: "fail" }], mismatches: [] });
  assert.equal(openClassBHistory(dirs).forecast([row])[0].status, "fail");
  assert.equal(openClassAHistory(dirs).forecast([row])[0].status, "pass");
});

test("Class B first use also seals Class A & interleaved writers retain every namespace", (t) => {
  const dirs = location(t);
  const b = openClassBHistory(dirs);
  const a = openClassAHistory(dirs);
  const b2 = openClassBHistory(dirs);
  for (const [history, id] of [[b, "batch:one"], [a, "scan"], [b2, "batch:two"]]) {
    const row = fingerprint(id, "source-a");
    history.record({ fingerprints: [row], retained: [{ id, key: row.key, status: "pass" }], mismatches: [] });
  }
  assert.equal(openClassAHistory(dirs).forecast([fingerprint("scan", "source-a")])[0].expected, "hit");
  assert.deepEqual(openClassBHistory(dirs).forecast(["batch:one", "batch:two"].map((id) => fingerprint(id, "source-a"))).map((row) => row.expected), ["hit", "hit"]);
  assert.throws(() => b.record({ mismatches: ["unexpected hit"] }), /refused Class B/);
});

test("legacy Class A history stays readable without inventing Class B evidence", (t) => {
  const dirs = location(t);
  const a = openClassAHistory(dirs);
  const row = fingerprint("legacy", "source-a");
  a.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  const document = JSON.parse(JSON.parse(fs.readFileSync(a.file, "utf8")).body);
  const body = JSON.stringify({ schema: 1, namespace: document.namespace, rows: document.stages.A });
  fs.writeFileSync(a.file, JSON.stringify({ body, sha256: createHash("sha256").update(body).digest("hex") }));
  const legacy = fs.readFileSync(a.file, "utf8");
  assert.equal(openClassAHistory(dirs).forecast([row])[0].expected, "hit");
  const notes = [];
  const b = openClassBHistory({ ...dirs, onRestart: (n) => notes.push(n) });
  assert.equal(notes.length, 1); assert.match(notes[0].reason, /before compile results were recorded/);
  assert.equal(fs.readFileSync(notes[0].historyAside, "utf8"), legacy, "the old history is kept as it was");
  assert.equal(JSON.parse(JSON.parse(fs.readFileSync(a.file, "utf8")).body).schema, 4);
  assert.equal(b.forecast([{ ...row, invocationId: row.id }])[0].expected, "run");
  assert.equal(openClassAHistory(dirs).forecast([row])[0].expected, "run", "Class A starts again with the store it belongs to");
  if (notes[0].storeAside) fs.rmSync(notes[0].storeAside, { recursive: true, force: true });
  fs.rmSync(notes[0].historyAside, { force: true });
});

test("Class B restarts a populated store that has no history, and keeps the old one beside it", (t) => {
  const dirs = location(t);
  fs.mkdirSync(dirs.storeDir);
  fs.writeFileSync(path.join(dirs.storeDir, "live-result.json"), JSON.stringify({ status: "pass" }));
  const notes = [];
  const b = openClassBHistory({ ...dirs, onRestart: (n) => notes.push(n) });
  assert.equal(notes.length, 1);
  assert.ok(fs.existsSync(path.join(notes[0].storeAside, "live-result.json")));
  assert.deepEqual(fs.readdirSync(dirs.storeDir), []);
  const row = { ...fingerprint("b-row", "source-a"), invocationId: "b-row" };
  assert.equal(b.forecast([row])[0].expected, "run");
  fs.rmSync(notes[0].storeAside, { recursive: true, force: true });
});

test("Class B handles uncacheable rows, groups, changed & reverted keys", (t) => {
  const dirs = location(t);
  const cold = openClassBHistory(dirs);
  assert.deepEqual(cold.forecast([{ id: "test:uncacheable", uncacheableReason: "runtime test" }]), [{ id: "test:uncacheable", expected: "uncacheable", reason: "runtime test" }]);
  const first = fingerprint("check:batch:members", "member-a");
  const changed = fingerprint(first.id, "member-b");
  cold.record({ fingerprints: [first], retained: [{ id: first.id, key: first.key, status: "pass" }], mismatches: [] });
  const warm = openClassBHistory(dirs);
  assert.equal(warm.forecast([changed])[0].expected, "run");
  warm.record({ fingerprints: [changed], retained: [{ id: changed.id, key: changed.failureKey, status: "fail" }], mismatches: [] });
  assert.deepEqual(openClassBHistory(dirs).forecast([first, changed]).map((row) => [row.expected, row.status]), [["hit", "pass"], ["hit", "fail"]]);
  assert.throws(() => openClassBHistory(dirs).forecast([{ ...changed, key: fingerprint("unexplained", "key").key, failureKey: undefined }]), /Cause unknown/);
});

test("Class B identifies invocation changes & rejects unexplained group keys", (t) => {
  const dirs = location(t);
  const first = { ...fingerprint("check:member", "same-inputs"), invocationId: "batch:a,b" };
  const changed = { ...first, key: fingerprint("batch:a,c", "same-inputs").key, invocationId: "batch:a,c" };
  const cold = openClassBHistory(dirs);
  cold.record({ fingerprints: [first], retained: [{ id: first.id, key: first.key, status: "pass" }], mismatches: [] });
  const warm = openClassBHistory(dirs);
  const forecast = warm.forecast([changed])[0];
  assert.equal(forecast.expected, "run");
  assert.deepEqual(forecast.changes.invocation, { from: first.invocationId, to: changed.invocationId });
  assert.throws(() => warm.forecast([{ ...changed, invocationId: first.invocationId }]), /Cause unknown/);
  assert.throws(() => warm.record({ fingerprints: [changed], retained: [{ id: changed.id, key: first.key, status: "pass" }], mismatches: [] }), /stored evidence does not match frozen identity/);
});

test("legacy schema 2 history rotates once onto schema 4, and schema 4 still flags non-input drift as expected hit", (t) => {
  const dirs = location(t);
  const a = openClassAHistory(dirs);
  const row = fingerprint("upgrade-row", "source-a");
  a.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  const document = JSON.parse(JSON.parse(fs.readFileSync(a.file, "utf8")).body);
  const legacyBody = JSON.stringify({ ...document, schema: 2 });
  fs.writeFileSync(a.file, JSON.stringify({ body: legacyBody, sha256: createHash("sha256").update(legacyBody).digest("hex") }));
  const notes = [];
  const rotated = openClassAHistory({ ...dirs, onRestart: (n) => notes.push(n) });
  assert.equal(notes.length, 1);
  assert.match(notes[0].reason, /cross-gate schema 4/);
  assert.equal(JSON.parse(JSON.parse(fs.readFileSync(a.file, "utf8")).body).schema, 4);
  assert.equal(rotated.forecast([row])[0].expected, "run");
  rotated.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  const drifted = { ...row, key: createHash("sha256").update("drifted").digest("hex"), toolVersion: "other-tool" };
  assert.equal(openClassAHistory(dirs).forecast([drifted])[0].expected, "hit");
  if (notes[0].storeAside) fs.rmSync(notes[0].storeAside, { recursive: true, force: true });
  fs.rmSync(notes[0].historyAside, { force: true });
});

test("NN-14: a schema-3 history written under the old tool-version key is left alone; schema 4 starts empty beside it, so no row diverges on the new key shape", (t) => {
  const dirs = location(t);
  const store = path.resolve(dirs.storeDir);
  const namespace = createHash("sha256").update(process.platform === "win32" ? store.toLowerCase() : store).digest("hex");
  const older = openClassAHistory(dirs);
  const row = fingerprint("compile-row", "source-a");
  older.record({ fingerprints: [row], retained: [{ id: row.id, key: row.key, status: "pass" }], mismatches: [] });
  const schema3 = path.join(dirs.historyRoot, namespace + ".schema3.json");
  fs.renameSync(older.file, schema3);
  fs.writeFileSync(path.join(dirs.storeDir, "kept.json"), "{}");
  const before = fs.readFileSync(schema3, "utf8");
  const notes = [];
  const next = openClassAHistory({ ...dirs, onRestart: (n) => notes.push(n) });
  assert.deepEqual(notes, [], "nothing is restarted and the store is not set aside");
  assert.equal(fs.readFileSync(schema3, "utf8"), before, "the older gate's history is untouched");
  assert.ok(fs.existsSync(path.join(dirs.storeDir, "kept.json")));
  const moved = { ...row, key: createHash("sha256").update("new key shape").digest("hex"), toolVersion: "cargo 1.99.1 + broker-protocol:rustright.build-control.client.v2" };
  assert.equal(next.forecast([moved])[0].expected, "run", "no prior row, so a miss is expected and nothing stops");
});

test("a store that replaces an earlier one carries over its Class A results and stops a cold Class B until Adrian approves it", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "class-a-history-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const historyRoot = path.join(root, "history");
  const earlierStore = path.join(root, "rightkit-gate-cache");
  const storeDir = earlierStore + "-v4";
  const sha = (v) => createHash("sha256").update(v).digest("hex");
  const scan = fingerprint("license", "source-a");
  const compile = { ...fingerprint("clippy:rust:app", "source-a"), invocationId: "clippy:rust:app" };
  fs.mkdirSync(earlierStore, { recursive: true });
  fs.mkdirSync(historyRoot, { recursive: true });
  fs.writeFileSync(path.join(earlierStore, scan.key + ".json"), JSON.stringify({ key: scan.key, row: { id: scan.id, status: "pass" } }));
  const earlierNamespace = sha(process.platform === "win32" ? path.resolve(earlierStore).toLowerCase() : path.resolve(earlierStore));
  const last = (f) => ({ key: f.key, inputs: f.inputs, toolVersion: f.toolVersion, inherited: f.environment });
  const body = JSON.stringify({ schema: 3, namespace: earlierNamespace, stages: { A: [[scan.id, { passes: [scan.key], failures: [], last: last(scan) }]], B: [[compile.id, { passes: [compile.key], failures: [], last: { ...last(compile), invocationId: compile.id } }]] } });
  fs.writeFileSync(path.join(historyRoot, earlierNamespace + ".schema3.json"), JSON.stringify({ sha256: sha(body), body }));

  const a = openClassAHistory({ historyRoot, storeDir });
  assert.deepEqual(a.forecast([scan]).map((r) => [r.expected, r.status]), [["hit", "pass"]]);
  assert.ok(fs.existsSync(path.join(storeDir, scan.key + ".json")), "the result file the row names is in the new store");
  assert.deepEqual(a.forecast([fingerprint("license", "source-b")]).map((r) => r.expected), ["run"]);

  const b = openClassBHistory({ historyRoot, storeDir });
  assert.throws(() => b.forecast([compile]), /has no history, and the store it replaced .* had 1 row\(s\): all 1 row\(s\) of this run would run cold .* Nothing was dispatched/);
  // The only approval is Adrian's per-commit file; nothing written beside the history allows the run.
  const namespace = sha(process.platform === "win32" ? path.resolve(storeDir).toLowerCase() : path.resolve(storeDir));
  fs.writeFileSync(path.join(historyRoot, namespace + ".cold-approved.json"), JSON.stringify({ approvedBy: "Adrian", words: "go" }));
  const commit = "0".repeat(40);
  assert.throws(() => b.forecast([compile], { commit, platform: "win32" }), /would run cold .* creating D:\\scratch\\gate-ready\\approvals\\0{40}\.txt himself/);
  assert.throws(() => b.forecast([compile], { commit, platform: "linux" }), /would run cold/);
  assert.equal(coldRunApprovalFile("not-a-commit", { platform: "win32" }), null);
  assert.equal(coldRunApprovalFile(commit, { platform: "darwin" }), "/Volumes/D/scratch/gate-ready/approvals/" + commit + ".txt");
});
