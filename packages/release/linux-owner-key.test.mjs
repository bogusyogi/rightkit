import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { gzipSync } from "node:zlib";
import { packLinuxArtifacts } from "./linux-artifacts.mjs";
import { linuxOwnerKeyFindings, readLinuxOwnerKeys, requireLinuxOwnerKey, tarGzParts } from "./linux-owner-key.mjs";
import { publishLinuxArtifacts } from "./linux-publish.mjs";

const dev = readLinuxOwnerKeys().development;
const owner = Buffer.from(`04${"ab".repeat(64)}`, "hex");
const withOwner = { development: dev, owner };
const app = (...keys) => Buffer.concat([Buffer.from("\x7fELF app code "), ...keys, Buffer.from(" more code")]);

test("the record's development key is the one rightkit-control compiles in", () => {
  const source = readFileSync(new URL("../../crates/rightkit-control/src/pass/verify.rs", import.meta.url), "utf8");
  const body = /const LINUX_DEVELOPMENT_KEY: \[u8; 65\] = \[([^\]]*)\];/.exec(source);
  assert.ok(body, "verify.rs names LINUX_DEVELOPMENT_KEY");
  const bytes = Buffer.from([...body[1].matchAll(/0x([0-9a-f]{2})/gi)].map((m) => parseInt(m[1], 16)));
  assert.deepEqual(bytes, dev);
});

test("until the owner's key is recorded, every Linux release is refused", () => {
  assert.equal(readLinuxOwnerKeys().owner, null);
  const findings = linuxOwnerKeyFindings([{ name: "app", bytes: app() }]);
  assert.equal(findings.length, 1);
  assert.match(findings[0], /has not been recorded/);
});

test("a release carrying the development key is refused, even beside the owner's key", () => {
  const findings = linuxOwnerKeyFindings([{ name: "bin/app", bytes: app(owner, dev) }], withOwner);
  assert.deepEqual(findings, ["bin/app carries the Linux development key; a Linux release must not (K12, bogusyogi/orthic#48)"]);
});

test("a release without the owner's key is refused; one with it alone passes", () => {
  assert.match(linuxOwnerKeyFindings([{ name: "bin/app", bytes: app() }], withOwner)[0], /no shipped file carries/);
  assert.deepEqual(linuxOwnerKeyFindings([{ name: "lib", bytes: app() }, { name: "bin/app", bytes: app(owner) }], withOwner), []);
  assert.doesNotThrow(() => requireLinuxOwnerKey([{ name: "bin/app", bytes: app(owner) }], withOwner));
});

test("a packed archive is read uncompressed", () => {
  const parts = tarGzParts("app.tar.gz", gzipSync(app(dev)));
  assert.match(linuxOwnerKeyFindings(parts, withOwner)[0], /app.tar.gz carries the Linux development key/);
});

test("pack refuses before writing anything when an included file carries the development key", () => {
  const root = mkdtempSync(path.join(tmpdir(), "rk-linux-key-"));
  mkdirSync(path.join(root, "dist"));
  writeFileSync(path.join(root, "dist", "app"), app(dev));
  const run = () => assert.fail("pack ran a tool before the key check");
  assert.throws(
    () => packLinuxArtifacts({ root, archive: { name: "app", include: ["dist/app"] }, app: "app", version: "1.0.0", commit: "a".repeat(40), split: null, outDir: path.join(root, "out"), run: (cmd) => (cmd === "uname" ? { status: 0, stdout: "x86_64\n" } : run()), log: () => {}, ownerKeys: withOwner }),
    /dist\/app carries the Linux development key/,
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
    /carries the Linux development key[\s\S]*nothing was uploaded/,
  );
  assert.equal(uploaded, 0);
});
