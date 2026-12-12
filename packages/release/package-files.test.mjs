import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.dirname(fileURLToPath(import.meta.url));
const pkg = JSON.parse(fs.readFileSync(path.join(ROOT, "package.json"), "utf8"));
const posix = (p) => p.split(path.sep).join("/");

function matcher(pattern) {
  const body = pattern.replace(/^!/, "");
  const re = new RegExp(`^${body.split("*").map((part) => part.replace(/[.+?^${}()|[\]\\]/g, "\\$&")).join("[^/]*")}(?:/.*)?$`);
  return (file) => re.test(file);
}
const rules = pkg.files.map((f) => ({ include: !f.startsWith("!"), test: matcher(f) }));
export const published = (file) => file === "package.json" || rules.reduce((decided, rule) => (rule.test(file) ? rule.include : decided), false);

function relativeImports(source) {
  const found = new Set();
  for (const re of [/\bfrom\s+["'](\.{1,2}\/[^"']+)["']/g, /\bimport\s+["'](\.{1,2}\/[^"']+)["']/g, /\bimport\(\s*["'](\.{1,2}\/[^"']+)["']\s*\)/g]) {
    for (const m of source.matchAll(re)) if (/\.(?:mjs|cjs|js|json)$/.test(m[1])) found.add(m[1]);
  }
  return [...found];
}

const entryPoints = () => {
  const bins = typeof pkg.bin === "string" ? [pkg.bin] : Object.values(pkg.bin ?? {});
  const exported = [];
  const walk = (v) => { if (typeof v === "string") exported.push(v); else if (v && typeof v === "object") Object.values(v).forEach(walk); };
  walk(pkg.exports ?? {});
  if (typeof pkg.main === "string") exported.push(pkg.main);
  return [...new Set([...bins, ...exported].filter((f) => /\.m?js$/.test(f)).map((f) => posix(path.normalize(f))))];
};

test("the files list has the shapes this test reads: no pattern with a directory wildcard", () => {
  for (const f of pkg.files) assert.ok(!f.includes("**"), `${f}: this test reads a single-segment * only; extend matcher() before using **`);
});

test("every module the entry points import is published", () => {
  const entries = entryPoints();
  assert.ok(entries.includes("bin/rightkit-gate.mjs"), `bin/rightkit-gate.mjs is an entry point (found ${entries.join(", ")})`);
  const seen = new Set(); const queue = [...entries]; const missing = [];
  while (queue.length) {
    const file = queue.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    const abs = path.join(ROOT, file);
    if (!fs.existsSync(abs)) { missing.push(`${file} (does not exist in the package source)`); continue; }
    if (!published(file)) missing.push(`${file} (not covered by package.json files)`);
    if (!/\.m?js$/.test(file)) continue;
    for (const spec of relativeImports(fs.readFileSync(abs, "utf8"))) {
      const target = posix(path.normalize(path.join(path.dirname(file), spec)));
      if (target.startsWith("..")) continue;
      queue.push(target);
    }
  }
  assert.deepEqual(missing, [], `entry points load ${missing.length} file(s) the tarball would not carry`);
  assert.ok(seen.has("gate/go-door.mjs"), "the walk reaches gate/go-door.mjs (bin/rightkit-gate.mjs imports it)");
  assert.ok(seen.has("gate/install-hook-command.mjs"), "the walk reaches gate/install-hook-command.mjs (bin/rightkit-gate.mjs loads it with import())");
});

test("test files are not published", () => {
  assert.equal(published("gate/gate.test.mjs"), false);
  assert.equal(published("package-files.test.mjs"), false);
  assert.equal(published("gate/go-door.mjs"), true);
});

test("every file of the gate's contract test is published: trusted-gate promote reads each one from the installed candidate", () => {
  const contract = JSON.parse(fs.readFileSync(path.join(ROOT, "contract-nn.json"), "utf8"));
  const missing = (contract.runnerFiles ?? []).filter((f) => !published(f));
  assert.deepEqual(missing, [], `trusted-gate promote refused: ${missing.join(", ")} not in the package`);
});

test("the files list names no file that does not exist, and the retired development.mjs is neither a file nor an export", () => {
  const fileEntries = pkg.files.filter((f) => !f.startsWith("!") && !f.includes("*"));
  const absent = fileEntries.filter((f) => !fs.existsSync(path.join(ROOT, f)));
  assert.deepEqual(absent, [], "package.json files names a file that is not in the package source");
  assert.equal(fs.existsSync(path.join(ROOT, "development.mjs")), false, "development.mjs is retired (NN-5)");
  assert.equal(Object.hasOwn(pkg.exports, "./development.mjs"), false);
  assert.ok(fs.existsSync(path.join(ROOT, pkg.exports["./command-resolve.mjs"])), "resolveCommand lives in command-resolve.mjs");
});
