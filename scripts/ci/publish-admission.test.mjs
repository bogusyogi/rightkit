// publish-direct.yml's upload job runs `reviewed-candidate.mjs run-qualified` from a sparse checkout (RA-21). Every file that
// command loads must be in the list: its static imports, and the modules its own functions import at run time
// (prepareQualified onward in reviewed-candidate.mjs; publish-admission.mjs is one), with their static imports. The run-time
// imports above prepareQualified, and any deeper down, belong to other commands.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const STATIC = /^\s*(?:import|export)\s[^;]*?from\s+["'](\.[^"']+)["']|^\s*import\s+["'](\.[^"']+)["']/gm;
const RUN_TIME = /import\(\s*["'](\.[^"']+)["']\s*\)/g;

const ROUTE = "scripts/ci/reviewed-candidate.mjs", FROM = "export async function prepareQualified(";

export function loadedBy(entry, from) {
  const seen = new Set(), queue = [entry];
  while (queue.length) {
    const file = queue.pop();
    if (seen.has(file) || !fs.existsSync(path.join(root, file))) continue; // a path quoted in a comment or a message is no file
    seen.add(file);
    const text = read(file);
    const at = (spec) => path.posix.normalize(path.posix.join(path.posix.dirname(file), spec));
    for (const m of text.matchAll(STATIC)) queue.push(at(m[1] ?? m[2]));
    if (file === entry && from) for (const m of text.slice(text.indexOf(from)).matchAll(RUN_TIME)) queue.push(at(m[1]));
  }
  return [...seen].sort();
}

test("publish-direct's sparse checkout holds every file run-qualified loads", () => {
  const listed = read(".github/workflows/publish-direct.yml").split("\n").map((line) => line.trim().replace(/^\//, "")).filter((line) => /^[\w.@-]+(\/[\w.@-]+)*\/?$/.test(line));
  const held = (file) => listed.some((entry) => entry === file || file.startsWith(entry.replace(/\/?$/, "/")));
  const loaded = loadedBy(ROUTE, FROM);
  assert.ok(read(ROUTE).includes(FROM) && loaded.includes("scripts/ci/publish-admission.mjs"), "the upload command no longer loads publish-admission.mjs the way this test reads it");
  assert.deepEqual(loaded.filter((file) => !held(file)), []);
});

test("the pin check is loaded by admit alone, never by the upload step", () => {
  assert.ok(!loadedBy(ROUTE, FROM).includes("scripts/preflight.mjs"));
  assert.ok(!loadedBy("scripts/ci/publish-admission.mjs").includes("scripts/ci/publish-pins.mjs"));
  assert.match(read("scripts/ci/publish-admission.mjs"), /await import\("\.\/publish-pins\.mjs"\)\)\.refusedPins/);
});
