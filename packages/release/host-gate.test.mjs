import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { missingModules, newestInstalledGate, pinnedNode, readGatePointer, trustedGate, writeGatePointer } from "../build-control-policy/src/host-gate.mjs";

const sha = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
const PKG = "node_modules/@rightkit/release";

function install(root, version, files, { salt = "" } = {}) {
  const all = { "package.json": JSON.stringify({ name: "@rightkit/release", version }), ...files };
  const lines = Object.entries(all).sort(([a], [b]) => (a < b ? -1 : 1)).map(([rel, text]) => `./${PKG}/${rel}\tfile\t-\t${sha(text)}`);
  if (salt) lines.push(`./.modules.yaml\tfile\t-\t${sha(salt)}`);
  const manifest = `${lines.join("\n")}\n`;
  const name = sha(manifest);
  for (const [rel, text] of Object.entries(all)) { const f = path.join(root, name, PKG, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, text); }
  if (salt) fs.writeFileSync(path.join(root, name, ".modules.yaml"), salt);
  fs.writeFileSync(path.join(root, `${name}.manifest.txt`), manifest);
  return name;
}
const ENTRY = 'import "../seam.mjs";\nexport const run = async () => (await import("../gate/compile.mjs")).compile();\n';
const COMPLETE = { "bin/rightkit-gate.mjs": ENTRY, "seam.mjs": "export const seam = 1;\n", "gate/compile.mjs": "export const compile = () => 0;\n" };
const WITHOUT_GATE = { "bin/rightkit-gate.mjs": ENTRY, "seam.mjs": "export const seam = 1;\n" };
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), "host-gate-"));
const pick = (root) => newestInstalledGate({ root });

test("the newest sealed install is chosen; with none the answer is null", () => {
  const root = tmp();
  assert.equal(pick(root), null);
  install(root, "0.6.56", COMPLETE);
  const newest = install(root, "0.6.58", COMPLETE);
  install(root, "0.6.9", COMPLETE);
  const got = pick(root);
  assert.equal(got.version, "0.6.58"); assert.equal(got.install, newest); assert.deepEqual(got.missing, []); assert.deepEqual(got.skipped, []);
});

test("an install whose entry loads a module the package lacks still runs, and is named INCOMPLETE at every launch (0.6.57 had no gate/ folder)", () => {
  const root = tmp();
  install(root, "0.6.56", COMPLETE);
  const broken = install(root, "0.6.57", WITHOUT_GATE);
  const got = pick(root);
  assert.equal(got.version, "0.6.57", "the newest stays the one that runs: the version before it may be one the broker refuses");
  assert.equal(got.install, broken); assert.deepEqual(got.missing, ["gate/compile.mjs"]);
  const lines = [];
  const entry = trustedGate({ root, warn: (line) => lines.push(line) });
  assert.ok(entry.endsWith(path.join("bin", "rightkit-gate.mjs")));
  assert.equal(lines.length, 1); assert.match(lines[0], /installed gate 0\.6\.57 is INCOMPLETE: it loads gate\/compile\.mjs, which its package does not contain/);
  install(root, "0.6.58", COMPLETE);
  const after = []; trustedGate({ root, warn: (line) => after.push(line) });
  assert.deepEqual(after, []);
});

test("an install with a changed file is passed over, said aloud, and the next one runs; when none is intact the launcher refuses", () => {
  const root = tmp();
  const old = install(root, "0.6.56", COMPLETE);
  const newest = install(root, "0.6.58", COMPLETE);
  fs.writeFileSync(path.join(root, newest, PKG, "seam.mjs"), "export const seam = 2; // edited after install\n");
  const got = pick(root);
  assert.equal(got.version, "0.6.56"); assert.equal(got.install, old);
  assert.deepEqual(got.skipped.map((s) => [s.version, s.reason]), [["0.6.58", "a file no longer matches its manifest"]]);
  const lines = []; trustedGate({ root, warn: (line) => lines.push(line) });
  assert.match(lines[0], /installed gate 0\.6\.58 \([0-9a-f]{12}\) is not used: a file no longer matches its manifest/);
  fs.writeFileSync(path.join(root, old, PKG, "seam.mjs"), "tampered\n");
  assert.throws(() => trustedGate({ root, warn: () => {} }), /no installed gate is intact \(2 install\(s\) passed over/);
});

test("two installs of one version: the choice is the same whatever order the directory lists them in", () => {
  const root = tmp();
  const a = install(root, "0.6.58", COMPLETE, { salt: "first install" });
  const b = install(root, "0.6.58", COMPLETE, { salt: "second install" });
  assert.notEqual(a, b);
  const expected = [a, b].sort()[0];
  const names = fs.readdirSync(root);
  for (const order of [names, [...names].reverse()]) assert.equal(newestInstalledGate({ root, list: () => order }).install, expected);
});

test("missingModules follows static and import() specifiers that name an extension, and nothing else", () => {
  const files = new Map(Object.keys({ ...COMPLETE, "package.json": "" }).map((rel) => [`./${PKG}/${rel}`, "x"]));
  const text = (rel) => ({ ...COMPLETE, "bin/rightkit-gate.mjs": `${ENTRY}// prose: from "./x" and import("../other")\nimport "../../outside/pkg.mjs";\n` })[rel.slice(`./${PKG}/`.length)];
  assert.deepEqual(missingModules(files, text), [], "a specifier without an extension is prose; a path that leaves the package is another package's");
  files.delete(`./${PKG}/seam.mjs`);
  assert.deepEqual(missingModules(files, text), ["seam.mjs"]);
});

const POINTER = "gate-pointer.json";
const pointerFile = (root) => path.join(root, POINTER);
const putPointer = (root, fields) => fs.writeFileSync(pointerFile(root), `${JSON.stringify(fields)}\n`);
const NODE = process.execPath;

test("writeGatePointer writes through a same-directory temp file and renames it over the old pointer, leaving no temp behind", () => {
  const root = tmp();
  const a = install(root, "0.6.58", COMPLETE);
  const b = install(root, "0.6.59", COMPLETE);
  writeGatePointer({ root, action: "promote", install: a, version: "0.6.58", node: NODE });
  const first = readGatePointer({ root });
  assert.equal(first.action, "promote"); assert.equal(first.install, a); assert.equal(first.version, "0.6.58"); assert.equal(first.node, NODE); assert.ok(!Number.isNaN(Date.parse(first.at)));
  writeGatePointer({ root, action: "demote", install: b, version: "0.6.59", node: NODE });
  const got = readGatePointer({ root });
  assert.equal(got.install, b); assert.equal(got.action, "demote");
  assert.deepEqual(fs.readdirSync(root).filter((n) => n.includes("gate-pointer")), [POINTER], "no temp file is left in the directory");
  assert.ok(fs.readFileSync(pointerFile(root), "utf8").endsWith("}\n"));
});

test("writeGatePointer refuses what promote/demote do not write, and writes nothing", () => {
  const root = tmp();
  const a = install(root, "0.6.58", COMPLETE);
  const before = fs.readdirSync(root).sort();
  assert.throws(() => writeGatePointer({ root, action: "install", install: a, node: NODE }), /only be written by promote\/demote/);
  assert.throws(() => writeGatePointer({ root, action: "promote", install: "abc", node: NODE }), /install digest/);
  assert.throws(() => writeGatePointer({ root, action: "promote", install: a }), /absolute pinned node path/);
  assert.throws(() => writeGatePointer({ root, action: "promote", install: a, node: "node" }), /absolute pinned node path/);
  assert.deepEqual(fs.readdirSync(root).sort(), before);
});

test("a write that cannot complete leaves the previous pointer untouched and no temp file", () => {
  const root = tmp();
  const a = install(root, "0.6.58", COMPLETE);
  fs.mkdirSync(pointerFile(root));
  assert.throws(() => writeGatePointer({ root, action: "promote", install: a, node: NODE }));
  assert.ok(fs.statSync(pointerFile(root)).isDirectory());
  assert.deepEqual(fs.readdirSync(root).filter((n) => n.startsWith(POINTER)), [POINTER]);
  const missing = path.join(tmp(), "no-such-dir");
  assert.throws(() => writeGatePointer({ root: missing, action: "promote", install: a, node: NODE }));
  assert.equal(fs.existsSync(missing), false);
});

test("with no pointer the newest-install rule applies and the launcher's own Node runs", () => {
  const root = tmp();
  const newest = install(root, "0.6.58", COMPLETE);
  install(root, "0.6.56", COMPLETE);
  assert.equal(readGatePointer({ root }), null);
  assert.equal(pick(root).install, newest);
  assert.equal(pinnedNode({ root }), process.execPath);
});

test("a pointer picks its install even when a newer intact one exists", () => {
  const root = tmp();
  const old = install(root, "0.6.56", COMPLETE);
  install(root, "0.6.58", COMPLETE);
  writeGatePointer({ root, action: "promote", install: old, version: "0.6.56", node: NODE });
  const got = pick(root);
  assert.equal(got.install, old); assert.equal(got.version, "0.6.56"); assert.deepEqual(got.skipped, []); assert.deepEqual(got.missing, []);
  assert.ok(trustedGate({ root, warn: () => {} }).startsWith(path.join(root, old)));
});

test("a pointer to a tampered install fails closed: no other install and no host pin is tried", () => {
  const root = tmp();
  const pointed = install(root, "0.6.56", COMPLETE);
  const other = install(root, "0.6.58", COMPLETE);
  writeGatePointer({ root, action: "promote", install: pointed, node: NODE });
  assert.equal(pick(root).install, pointed);
  fs.writeFileSync(path.join(root, pointed, PKG, "seam.mjs"), "export const seam = 2; // edited after install\n");
  assert.throws(() => pick(root), /gate pointer install [0-9a-f]{12} \(0\.6\.56\) is not used: a file no longer matches its manifest/);
  assert.throws(() => trustedGate({ root, warn: () => {} }), /gate pointer install/);
  assert.equal(fs.existsSync(path.join(root, other)), true, "the other install stayed intact and still was not used");
});

test("a pointer to an install whose manifest or entry is gone, or never existed, fails closed", () => {
  const root = tmp();
  const pointed = install(root, "0.6.56", COMPLETE);
  install(root, "0.6.58", COMPLETE);
  writeGatePointer({ root, action: "promote", install: pointed, node: NODE });
  fs.rmSync(path.join(root, `${pointed}.manifest.txt`));
  assert.throws(() => pick(root), /gate pointer names install [0-9a-f]{12}, which is not a sealed install here/);
  assert.throws(() => trustedGate({ root, warn: () => {} }), /not a sealed install here/);
  writeGatePointer({ root, action: "promote", install: "f".repeat(64), node: NODE });
  assert.throws(() => pick(root), /not a sealed install here/);
  const root2 = tmp(); const kept = install(root2, "0.6.57", COMPLETE);
  fs.rmSync(path.join(root2, kept, PKG, "bin", "rightkit-gate.mjs"));
  writeGatePointer({ root: root2, action: "promote", install: kept, node: NODE });
  assert.throws(() => pick(root2), /not a sealed install here/);
});

test("a pointer that exists but cannot be trusted fails closed instead of reading as no pointer", () => {
  const root = tmp();
  const a = install(root, "0.6.58", COMPLETE);
  fs.writeFileSync(pointerFile(root), "{ not json");
  assert.throws(() => readGatePointer({ root }), /not valid JSON/);
  assert.throws(() => pick(root), /not valid JSON/);
  assert.throws(() => pinnedNode({ root }), /not valid JSON/);
  putPointer(root, { action: "promote", install: "xyz", node: NODE });
  assert.throws(() => pick(root), /no valid install digest/);
  putPointer(root, { action: "promote", install: a });
  assert.throws(() => pick(root), /no absolute pinned node path/);
  assert.throws(() => pinnedNode({ root }), /no absolute pinned node path/);
  putPointer(root, { action: "promote", install: a, node: "node" });
  assert.throws(() => pinnedNode({ root }), /no absolute pinned node path/);
  fs.rmSync(pointerFile(root)); fs.mkdirSync(pointerFile(root));
  assert.throws(() => readGatePointer({ root }), /exists but cannot be read/);
});

test("pinnedNode returns the pointer's Node when it is a file, and refuses a pointer whose Node is absent (no fall back to this process's Node)", () => {
  const root = tmp();
  const a = install(root, "0.6.58", COMPLETE);
  const pinned = path.join(tmp(), path.basename(NODE));
  fs.copyFileSync(NODE, pinned);
  writeGatePointer({ root, action: "promote", install: a, node: pinned });
  assert.equal(pinnedNode({ root }), pinned);
  fs.rmSync(pinned);
  assert.throws(() => pinnedNode({ root }), /pins node at .* which is not a file/);
  writeGatePointer({ root, action: "promote", install: a, node: path.dirname(pinned) });
  assert.throws(() => pinnedNode({ root }), /which is not a file/);
});
