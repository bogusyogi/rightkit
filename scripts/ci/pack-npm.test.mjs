// pack-npm.sh whole, with the pins check on (PINS_CHECK=true): the archive goes into the folder it was given, whatever the pins check printed,
// and only the answer "not published yet" lets the check go on. The registry read (publish-pins) and pnpm are stand-ins on the PATH; every
// other command is the real one.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { stepBash } from "./step-bash.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = (prefix) => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); made.push(dir); return dir; };

/** A checkout-shaped folder with the script and one package; `node` answers publish-pins with PINS_REPLY and PINS_STATUS, and pnpm logs `pack`. */
function stage() {
  const root = tmp("rk-pack-npm-");
  fs.mkdirSync(path.join(root, "scripts", "ci"), { recursive: true });
  fs.copyFileSync(path.join(ROOT, "scripts", "ci", "pack-npm.sh"), path.join(root, "scripts", "ci", "pack-npm.sh"));
  // pack-npm.sh reads the gate's build closure from select.mjs (a file with no imports of its own).
  fs.copyFileSync(path.join(ROOT, "scripts", "ci", "select.mjs"), path.join(root, "scripts", "ci", "select.mjs"));
  fs.mkdirSync(path.join(root, "packages", "fx"), { recursive: true });
  fs.writeFileSync(path.join(root, "packages", "fx", "package.json"), JSON.stringify({ name: "@rightkit/fx", version: "0.1.0", main: "index.js" }));
  const bin = tmp("rk-pack-npm-bin-");
  const log = path.join(bin, "pnpm.log");
  fs.writeFileSync(path.join(bin, "node"), `#!/usr/bin/env bash
if [[ "$*" == *publish-pins.mjs* ]]; then printf '%b' "$PINS_REPLY"; exit "$PINS_STATUS"; fi
exec "$REAL_NODE" "$@"
`);
  fs.writeFileSync(path.join(bin, "pnpm"), `#!/usr/bin/env bash
if [ "$1" = pack ]; then echo "$*" >> "$PNPM_LOG"; exit 3; fi
exit 0
`);
  fs.chmodSync(path.join(bin, "node"), 0o755);
  fs.chmodSync(path.join(bin, "pnpm"), 0o755);
  return { root, bin, log };
}

function pack(staged, env, out, folder = "packages/fx") {
  return spawnSync(stepBash(), ["scripts/ci/pack-npm.sh", folder, out], {
    cwd: staged.root, encoding: "utf8",
    env: { ...process.env, PATH: `${staged.bin}${path.delimiter}${process.env.PATH}`, REAL_NODE: process.execPath, PNPM_LOG: staged.log, PINS_CHECK: "true", ...env },
  });
}

test("pins check on, nothing unpublished: the archive is packed into the folder given, not into the pins text", () => {
  const staged = stage();
  const out = tmp("rk-pack-npm-out-");
  const result = pack(staged, { PINS_REPLY: "", PINS_STATUS: "0" }, out);
  assert.equal(result.status, 3, result.stderr);
  assert.equal(fs.readFileSync(staged.log, "utf8").trim(), `pack --out ${out.replaceAll("\\", "/")}/package.tgz`);
});

test("a package folder given with backslashes (Node on Windows) is packed as the same folder with forward slashes", () => {
  const staged = stage();
  const out = tmp("rk-pack-npm-out-");
  const result = pack(staged, { PINS_REPLY: "", PINS_STATUS: "0" }, out, "packages\\fx");
  assert.equal(result.status, 3, result.stderr);
  assert.equal(fs.readFileSync(staged.log, "utf8").trim(), `pack --out ${out.replaceAll("\\", "/")}/package.tgz`);
});

test("pins check on, a pin not published yet: the check goes on and packs into the folder given", () => {
  const staged = stage();
  const out = tmp("rk-pack-npm-out-");
  const reply = "::error::not published: @rightkit/fx: reviewed closure pins @rightkit/dep 1.0.0, which npm does not hold. Fix: publish first\\n";
  const result = pack(staged, { PINS_REPLY: reply, PINS_STATUS: "1" }, out);
  assert.equal(result.status, 3, result.stderr);
  assert.equal(fs.readFileSync(staged.log, "utf8").trim(), `pack --out ${out.replaceAll("\\", "/")}/package.tgz`);
  assert.match(result.stderr, /not published yet/);
});

test("pins check on, any other pin problem: red, and nothing is packed", () => {
  const staged = stage();
  const out = tmp("rk-pack-npm-out-");
  const reply = "::error::not published: @rightkit/fx: pin of @rightkit/dep is not readable. Fix: check it\\n";
  const result = pack(staged, { PINS_REPLY: reply, PINS_STATUS: "1" }, out);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /a pin problem other than not published yet/);
  assert.equal(fs.existsSync(staged.log), false, "pnpm pack is never reached");
});

test("pins check on, a failure that names no problem: red", () => {
  const staged = stage();
  const out = tmp("rk-pack-npm-out-");
  const result = pack(staged, { PINS_REPLY: "", PINS_STATUS: "2" }, out);
  assert.equal(result.status, 1);
  assert.equal(fs.existsSync(staged.log), false);
});
