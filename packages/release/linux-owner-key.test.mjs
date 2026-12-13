import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { gzipSync } from "node:zlib";
import { packLinuxArtifacts } from "./linux-artifacts.mjs";
import { linuxOwnerKeyFindings, readLinuxOwnerKeys, requireLinuxOwnerKey, tarGzParts } from "./linux-owner-key.mjs";
import { publishLinuxArtifacts } from "./linux-publish.mjs";

const devKeys = readLinuxOwnerKeys().development;
const dev = devKeys[0].bytes;
const owner = Buffer.from(`04${"ab".repeat(64)}`, "hex");
const withOwner = { development: devKeys, owner };
const app = (...keys) => Buffer.concat([Buffer.from("\x7fELF app code "), ...keys, Buffer.from(" more code")]);

test("the record's development keys are the ones rightkit-control compiles in, in order", () => {
  const source = readFileSync(new URL("../../crates/rightkit-control/src/pass/verify.rs", import.meta.url), "utf8");
  const list = /#\[cfg\(target_os = "linux"\)\]\npub const LINUX_DEVELOPMENT_KEYS: &\[\[u8; 65\]\] = &\[([\s\S]*?)\n\];/.exec(source);
  assert.ok(list, "verify.rs names LINUX_DEVELOPMENT_KEYS for Linux");
  // Every entry must be an inline byte array: a key named by a constant, a macro or anything else this test cannot read
  // would be trusted by rightkit-control yet missing from the record, so the release check would never look for it.
  const body = list[1].replace(/^\s*\/\/.*$/gm, "");
  const inline = /\[\s*(?:0x[0-9a-f]{2}\s*,\s*)*0x[0-9a-f]{2}\s*,?\s*\]/gi;
  assert.equal(body.replace(inline, "").replace(/[\s,]/g, ""), "", "LINUX_DEVELOPMENT_KEYS holds only inline [0x.., ...] arrays");
  const compiled = [...body.matchAll(inline)].map((entry) => Buffer.from([...entry[0].matchAll(/0x([0-9a-f]{2})/gi)].map((m) => parseInt(m[1], 16))));
  assert.deepEqual(compiled, devKeys.map((key) => key.bytes));
  for (const key of compiled) assert.equal(key.length, 65);
});

test("the record refuses a malformed, repeated or owner-equal development key", () => {
  const fake = (record) => ({ fs: { readFileSync: () => JSON.stringify({ schema: "rightkit.linux-owner-key/2", owner: null, ...record }) } });
  const key = `04${"cd".repeat(64)}`;
  assert.throws(() => readLinuxOwnerKeys(fake({ development: "x" })), /not a list/);
  assert.throws(() => readLinuxOwnerKeys(fake({ development: [{ lane: "", key }] })), /does not name its lane/);
  assert.throws(() => readLinuxOwnerKeys(fake({ development: [{ lane: "A", key: "04" }] })), /not a 65-byte/);
  assert.throws(() => readLinuxOwnerKeys(fake({ development: [{ lane: "A", key }, { lane: "B", key }] })), /listed twice/);
  assert.throws(() => readLinuxOwnerKeys(fake({ development: [{ lane: "A", key }], owner: key })), /owner key is a development key/);
  assert.deepEqual(readLinuxOwnerKeys(fake({ development: [], owner: key })).development, []);
});

test("a release carrying any lane's development key is refused", () => {
  const second = { lane: "Other cloud", bytes: Buffer.from(`04${"ef".repeat(64)}`, "hex") };
  const keys = { development: [...devKeys, second], owner };
  assert.deepEqual(linuxOwnerKeyFindings([{ name: "bin/app", bytes: app(owner, second.bytes) }], keys), [
    "bin/app carries a Linux development key (Other cloud); a Linux release must not (K12, bogusyogi/orthic#48)",
  ]);
});

test("until the owner's key is recorded, every Linux release is refused", () => {
  assert.equal(readLinuxOwnerKeys().owner, null);
  const findings = linuxOwnerKeyFindings([{ name: "app", bytes: app() }]);
  assert.equal(findings.length, 1);
  assert.match(findings[0], /has not been recorded/);
});

test("a release carrying the development key is refused, even beside the owner's key", () => {
  const findings = linuxOwnerKeyFindings([{ name: "bin/app", bytes: app(owner, dev) }], withOwner);
  assert.deepEqual(findings, ["bin/app carries a Linux development key (CodeRight cloud); a Linux release must not (K12, bogusyogi/orthic#48)"]);
});

test("a release without the owner's key is refused; one with it alone passes", () => {
  assert.match(linuxOwnerKeyFindings([{ name: "bin/app", bytes: app() }], withOwner)[0], /no shipped file carries/);
  assert.deepEqual(linuxOwnerKeyFindings([{ name: "lib", bytes: app() }, { name: "bin/app", bytes: app(owner) }], withOwner), []);
  assert.doesNotThrow(() => requireLinuxOwnerKey([{ name: "bin/app", bytes: app(owner) }], withOwner));
});

test("a packed archive is read uncompressed", () => {
  const parts = tarGzParts("app.tar.gz", gzipSync(app(dev)));
  assert.match(linuxOwnerKeyFindings(parts, withOwner)[0], /app.tar.gz carries a Linux development key \(CodeRight cloud\)/);
});

test("pack refuses before writing anything when an included file carries the development key", () => {
  const root = mkdtempSync(path.join(tmpdir(), "rk-linux-key-"));
  mkdirSync(path.join(root, "dist"));
  writeFileSync(path.join(root, "dist", "app"), app(dev));
  const run = () => assert.fail("pack ran a tool before the key check");
  assert.throws(
    () => packLinuxArtifacts({ root, archive: { name: "app", include: ["dist/app"] }, app: "app", version: "1.0.0", commit: "a".repeat(40), split: null, outDir: path.join(root, "out"), run: (cmd) => (cmd === "uname" ? { status: 0, stdout: "x86_64\n" } : run()), log: () => {}, ownerKeys: withOwner }),
    /dist[\\/]app carries a Linux development key \(CodeRight cloud\)/,
  );
});

test("publish refuses an approved archive that carries the development key, and uploads nothing", async () => {
  const tar = gzipSync(app(dev));
  const { createHash } = await import("node:crypto");
  const sha = (b) => createHash("sha256").update(b).digest("hex");
  const manifest = Buffer.from(JSON.stringify({ schema: "rightkit.linux-artifacts/1", app: "app", version: "1.0.0", commit: "a".repeat(40), artifacts: { x86_64: { file: "app.tar.gz", sha256: sha(tar), size: tar.length } } }));
  const files = { "linux-artifacts.json": manifest, "app.tar.gz": tar };
  const fs = { existsSync: (f) => path.basename(f) in files, readFileSync: (f) => files[path.basename(f)], statSync: (f) => ({ size: files[path.basename(f)].length }) };
  let uploaded = 0;
  await assert.rejects(
    publishLinuxArtifacts({ outDir: "/out", app: "app", approve: sha(manifest), fs, upload: async () => { uploaded += 1; }, ownerKeys: withOwner, log: () => {} }),
    /carries a Linux development key \(CodeRight cloud\)[\s\S]*nothing was uploaded/,
  );
  assert.equal(uploaded, 0);
});
