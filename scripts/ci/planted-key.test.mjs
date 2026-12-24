import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { scanFolders } from "./gate-preflight.mjs";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const body = Buffer.from("made-up key, not a secret ".repeat(6)).toString("base64");
const madeUpKey = `-----BEGIN PRIVATE KEY-----\n${body}\n-----END PRIVATE KEY-----\n`;

function scratch(t) {
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "planted-key-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return (file, text) => {
    if (file === undefined) return dir;
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  };
}

test("the scan passes a clean folder and refuses a private key by its name and by its content", async (t) => {
  const put = scratch(t);
  put("named/notes.txt", "nothing secret\n");
  assert.equal(await scanFolders(put(), ["named"]), 1);
  put("named/signing.pem", madeUpKey);
  await assert.rejects(scanFolders(put(), ["named"]), /^Error: secret scan refused named\/signing\.pem$/);
  put("other/notes.txt", madeUpKey);
  await assert.rejects(scanFolders(put(), ["other"]), /^Error: secret scan refused other\/notes\.txt$/);
});

// The real step, as the gate starts it, in a made-up repository of a few files. Its other checks (the repository rules, foreign symbols and
// unrun tests) have their own tests and are replaced here; every other module it imports is the real one.
test("the preflight step of a named build scans the named folder and stops on a planted key", (t) => {
  const put = scratch(t);
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  const commit = () => {
    git(put(), "add", "-A");
    git(put(), "-c", "user.name=preflight test", "-c", "user.email=test@example.invalid", "-c", "core.hooksPath=", "commit", "-q", "--allow-empty", "-m", "made up");
  };
  const step = "scripts/ci/gate-preflight.mjs";
  const source = fs.readFileSync(path.join(root, step), "utf8");
  const url = (file) => JSON.stringify(pathToFileURL(path.join(root, file)).href);
  const replaced = {
    "scripts/ci/foreign-symbols.mjs": "export const checkForeignSymbols = () => ({});\n",
    "scripts/ci/unrun-tests.mjs": "export const unrunTests = () => [];\n",
    "scripts/preflight.mjs": `export { namedFolders } from ${url("scripts/preflight.mjs")};\nexport const main = async () => 0;\n`,
  };
  const imports = [...source.matchAll(/^import .* from "(\.[^"]+)";$/gm)].map((m) => path.posix.join("scripts/ci", m[1]));
  for (const file of Object.keys(replaced)) assert.ok(imports.includes(file), `${step} no longer imports ${file}`);
  for (const file of imports) put(file, replaced[file] ?? `export * from ${url(file)};\n`);
  put(step, source);
  put("packages/release/package.json", fs.readFileSync(path.join(root, "packages/release/package.json"), "utf8"));
  put(".gate.toml", '[[check]]\nid = "repository-preflight"\nreads_commit = true\n\n[workspace.named]\ndir = "named"\n');
  put("named/notes.txt", "nothing secret\n");
  git(put(), "init", "-q");
  // The step finds the installed parser and the repository's name through this link to the source checkout.
  put(".git/objects/info/alternates", `${path.resolve(root, git(root, "rev-parse", "--git-common-dir"), "objects")}\n`);
  commit();
  git(put(), "update-ref", "refs/remotes/origin/main", "HEAD");
  commit();
  const preflight = () => {
    const env = { ...process.env, GATE_LANE: "check", GATE_COMMIT: git(put(), "rev-parse", "HEAD"), GATE_WORKSPACES: "named" };
    delete env.NODE_TEST_CONTEXT;
    return spawnSync(process.execPath, [step], { cwd: put(), encoding: "utf8", env });
  };
  const clean = preflight();
  assert.equal(clean.status, 0, clean.stdout + clean.stderr);
  assert.match(clean.stdout, /no CI plan for a build that names its workspaces; 1 named directories scanned/);
  put("named/signing.pem", madeUpKey);
  commit();
  const planted = preflight();
  assert.equal(planted.status, 1, planted.stdout + planted.stderr);
  assert.match(planted.stderr, /secret scan refused named\/signing\.pem/);
});
