import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { buildCacheDigest, resolvedToolchainKey } from "./bin/rightkit-gate.mjs";
import { openClassBHistory } from "./class-a-cache-history.mjs";
import { gateIdentity } from "./gate/compile.mjs";
import { parseLock } from "./lock-graph.mjs";

// bogusyogi/rightkit#2088: a Class B unit key names the toolchain the broker runs, not the text of rust-toolchain(.toml).
const LOCK = '\n[[package]]\nname = "qa-e2e"\nversion = "0.1.0"\n';
const BT = (rustc, cargo = rustc) => ({ ok: true, rustc: { version: `rustc ${rustc} sha256:aaaa` }, cargo: { version: `cargo ${cargo} sha256:bbbb` } });
const sha = (v) => createHash("sha256").update(v).digest("hex");

function digestFor(toolchainText, toolchainKey) {
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["units/qa-e2e"]\n',
    "rust-toolchain.toml": toolchainText,
    "units/qa-e2e/Cargo.toml": '[package]\nname = "qa-e2e"\n',
    "units/qa-e2e/src/lib.rs": "pub fn f() {}\n",
  };
  const dirs = new Set(["."]);
  for (const f of Object.keys(files)) { const p = f.split("/"); for (let i = 1; i < p.length; i += 1) dirs.add(p.slice(0, i).join("/")); }
  const objectId = (p) => (p in files ? createHash("sha1").update(files[p]).digest("hex") : dirs.has(p) ? createHash("sha1").update(Object.keys(files).filter((f) => f.startsWith(p + "/")).map((f) => f + files[f]).join("\0")).digest("hex") : null);
  const digest = buildCacheDigest({
    objectId, headTree: "tree", rustUnits: [{ name: "qa-e2e", dir: "units/qa-e2e" }], cargoDir: ".", rustLock: parseLock(LOCK), crateFeatures: {},
    listFiles: (d) => Object.keys(files).filter((f) => d === "." || f.startsWith(d + "/")),
    readBlob: (f) => { if (!(f in files)) throw new Error("absent " + f); return files[f]; },
    onKeyError: (_scan, error) => assert.fail(error), ...(toolchainKey !== undefined ? { toolchainKey } : {}),
  });
  return {
    clippy: digest({ id: "clippy:qa-e2e", class: "B", args: ["cargo", "clippy", "-p", "qa-e2e", "--no-deps", "--all-targets", "--locked"] }),
    doc: digest({ id: "doc:qa-e2e:qa-e2e", class: "B", args: ["cargo", "doc", "--no-deps", "--lib", "-p", "qa-e2e", "--locked"] }),
    test: digest({ id: "test:rust:qa-e2e", class: "B", args: ["cargo", "test", "-p", "qa-e2e", "--locked"] }),
  };
}

test("two commits that differ only in rust-toolchain.toml text and resolve to the same broker toolchain share every Class B key", () => {
  const id = resolvedToolchainKey(BT("1.99.1 (abc 2026-11-01)"));
  const before = digestFor('[toolchain]\nchannel = "1.98.0"\n', id);
  const after = digestFor('[toolchain]\nchannel = "1.99.1"\n', id);
  assert.ok(before.clippy && before.doc && before.test);
  assert.deepEqual(after, before);
});

test("a different resolved toolchain gives a different key for every Class B kind", () => {
  const text = '[toolchain]\nchannel = "1.99.1"\n';
  const a = digestFor(text, resolvedToolchainKey(BT("1.99.1 (abc 2026-11-01)")));
  const b = digestFor(text, resolvedToolchainKey(BT("1.98.0 (def 2026-09-01)")));
  for (const k of ["clippy", "doc", "test"]) assert.notEqual(a[k], b[k], k);
});

test("with no resolved identity the toolchain file text still keys the row (the fallback is unchanged)", () => {
  assert.notEqual(digestFor("channel = 1\n", null).clippy, digestFor("channel = 2\n", null).clippy);
  assert.equal(resolvedToolchainKey({ ok: false }), null);
});

test("the forecast and the validated lookup read one key: a stored pass for the old toolchain text is a forecast hit on the new text", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-toolchain-key-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const options = { historyRoot: path.join(root, "history"), storeDir: path.join(root, "cache") };
  const id = resolvedToolchainKey(BT("1.99.1 (abc 2026-11-01)"));
  const row = (text, toolchainKey) => { const inputs = digestFor(text, toolchainKey).doc; return { id: "doc:qa-e2e:qa-e2e", key: sha(inputs), inputs, toolVersion: "tool", environment: "env", invocationId: "doc:qa-e2e:qa-e2e" }; };
  const history = openClassBHistory(options);
  const first = row('channel = "1.98.0"\n', id);
  history.record({ fingerprints: [first], retained: [{ id: first.id, key: first.key, status: "pass" }], mismatches: [] });
  const second = row('channel = "1.99.1"\n', id);
  assert.equal(second.key, first.key, "the lookup key");
  const [forecast] = openClassBHistory(options).forecast([second]);
  assert.equal(forecast.expected, "hit");
  assert.equal(forecast.key, second.key, "the forecast names the lookup key");
  const other = row('channel = "1.99.1"\n', resolvedToolchainKey(BT("1.98.0 (def 2026-09-01)")));
  assert.equal(openClassBHistory(options).forecast([other])[0].expected, "run");
});

test("the together-compile gate identity names the broker toolchain, not the file text, and falls back to the file when none resolves", () => {
  const ask = (text, bt) => gateIdentity({ commit: "c", snapshot: "/s", platform: "win32", client: "C:/rustright.exe", readFile: () => text, resolveToolchain: () => bt });
  const a = ask("1.98.0", BT("1.99.1 (abc)")); const b = ask("1.99.1", BT("1.99.1 (abc)")); const c = ask("1.99.1", BT("1.98.0 (def)"));
  assert.equal(a.toolchain, b.toolchain); assert.equal(a.toolchainResolved, true);
  assert.notEqual(a.toolchain, c.toolchain);
  const f1 = ask("1.98.0", { ok: false }); const f2 = ask("1.99.1", { ok: false });
  assert.equal(f1.toolchainResolved, false); assert.notEqual(f1.toolchain, f2.toolchain);
});
