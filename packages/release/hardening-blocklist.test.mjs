import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { hardeningAllowanceRules, parseHardeningBlocklist } from "./hardening-blocklist.mjs";

// orthic#35: the leak scan's private patterns live outside this package, and the scan does not pass without them.
// The patterns here are made up; the real ones are never in this repository.
const SCAN = fileURLToPath(new URL("./hardeningscan.mjs", import.meta.url));
const doc = (content, paths) => JSON.stringify({ schemaVersion: 1, kind: "rightkit-hardening-blocklist", content, ...(paths ? { paths } : {}) });
const RULES = [{ id: "made-up-path", pattern: "/home/example-builder/src", flags: "i", message: "local path leaked" },
  { id: "made-up-marker", pattern: "EXAMPLE_PROMPT", message: "prompt marker leaked", allowExact: "example_prompt" }];

function tmp(t) { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-hardening-")); t.after(() => fs.rmSync(dir, { recursive: true, force: true })); return dir; }
const scan = (cwd, ...args) => spawnSync(process.execPath, [SCAN, ...args], { cwd, encoding: "utf8" });

test("a blocklist is checked before it is used", () => {
  const parsed = parseHardeningBlocklist(doc(RULES, [{ id: "made-up-dir", pattern: "[/\\\\]example-models(?:$|[/\\\\])", message: "model folder shipped" }]));
  assert.deepEqual(parsed.content.map((r) => r.id), ["made-up-path", "made-up-marker"]);
  assert.deepEqual(hardeningAllowanceRules(parsed), { "made-up-marker": { exact: "example_prompt" } });
  for (const [bad, reason] of [
    ["{", /not valid JSON/], [JSON.stringify({ schemaVersion: 2, kind: "rightkit-hardening-blocklist", content: RULES }), /schemaVersion 1/],
    [doc([]), /at least one content rule/], [doc([{ ...RULES[0], pattern: "a*" }]), /matches the empty string/],
    [doc([{ ...RULES[0], pattern: "(" }]), /not a regular expression/], [doc([RULES[0], RULES[0]]), /listed twice/],
    [doc([{ ...RULES[0], flags: "g" }]), /flags may only be/], [doc([{ ...RULES[0], id: "Bad Id" }]), /lowercase slug/],
  ]) assert.throws(() => parseHardeningBlocklist(bad), reason);
});

test("the scan refuses to pass with no blocklist, and finds the private patterns with one", (t) => {
  const dir = tmp(t);
  fs.mkdirSync(path.join(dir, "art"));
  fs.writeFileSync(path.join(dir, "art", "app.bin"), "built from /home/example-builder/src/app\n");
  const missing = scan(dir, "--blocklist", path.join(dir, "absent.json"), "art");
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /private blocklist is missing/);
  fs.writeFileSync(path.join(dir, "blocklist.json"), doc(RULES));
  const found = scan(dir, "--blocklist", "blocklist.json", "art");
  assert.equal(found.status, 1);
  assert.match(found.stderr, /local path leaked/);
  fs.writeFileSync(path.join(dir, "art", "app.bin"), "clean\n");
  const clean = scan(dir, "--blocklist", "blocklist.json", "art");
  assert.equal(clean.status, 0, clean.stderr);
  // The public rules still apply with any blocklist.
  fs.writeFileSync(path.join(dir, "art", "app.bin"), "OPENAI_API_KEY\n");
  assert.match(scan(dir, "--blocklist", "blocklist.json", "art").stderr, /secret\/env key name leaked/);
});

test("the published package carries no private pattern", () => {
  const here = path.dirname(SCAN);
  for (const file of ["hardeningscan.mjs", "hardening-evidence.mjs", "hardening-blocklist.mjs"]) {
    const text = fs.readFileSync(path.join(here, file), "utf8");
    assert.doesNotMatch(text, /\/Users\/\w|C:\\\\Users\\\\\w|\w_prompt\b|\w_PROMPT|tdt_w|Qwen|Nemotron|dqlstm/, `${file} names a private pattern`);
  }
});

test("path rules judge the artifact from its own folder down, not the folders it was built in (a gate snapshot's src/)", (t) => {
  const dir = tmp(t);
  const list = path.join(dir, "blocklist.json");
  fs.writeFileSync(list, doc(RULES));
  const built = path.join(dir, "home", "builds", "9d12ce3e", "src", "app");
  fs.mkdirSync(path.join(built, "Product.app", "Contents", "tests"), { recursive: true });
  fs.writeFileSync(path.join(built, "Product.dmg"), "plain bytes");
  fs.writeFileSync(path.join(built, "Product.app", "Contents", "tests", "case.txt"), "x");
  const clean = scan(dir, "--blocklist", list, path.join(built, "Product.dmg"));
  assert.equal(clean.status, 0, clean.stderr);
  const shipped = scan(dir, "--blocklist", list, path.join(built, "Product.app"));
  assert.equal(shipped.status, 1);
  assert.match(shipped.stderr.split(path.sep).join("/"), /Product\.app\/Contents\/tests: source\/test tree shipped/);
  assert.doesNotMatch(shipped.stderr, /Product\.app: source\/test tree shipped/);
});
