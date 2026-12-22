import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { directWebLaunch, runWebBuild } from "./web-build.mjs";

function app(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-web-build-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const bin = path.join(root, "node_modules", "typescript", "bin");
  fs.mkdirSync(bin, { recursive: true });
  fs.writeFileSync(path.join(bin, "tsc"), 'require("node:fs").writeFileSync("ran.txt", "ran"); process.exit(Number(process.env.TSC_EXIT ?? 0));\n');
  fs.writeFileSync(path.join(root, "tsconfig.json"), '{ "compilerOptions": { "noEmit": true } }\n');
  return root;
}
const run = (root, steps) => runWebBuild(steps, { appRoot: root, requireDoor: () => null, log: () => {} });
const tsc = (over = {}) => ({ node: "node_modules/typescript/bin/tsc", ...over });

test("a type-check step runs, because no gate check runs tsc", (t) => {
  for (const args of [[], ["--noEmit"]]) {
    const root = app(t);
    assert.equal(run(root, [tsc({ args })]), 0);
    assert.equal(fs.existsSync(path.join(root, "ran.txt")), true, `tsc ${args.join(" ")} ran`);
  }
});

test("a type error stops the web build before the next step", (t) => {
  const root = app(t);
  fs.writeFileSync(path.join(root, "next.cjs"), 'require("node:fs").writeFileSync("next.txt", "");\n');
  assert.equal(run(root, [tsc({ env: { TSC_EXIT: "2" } }), { node: "next.cjs" }]), 2);
  assert.equal(fs.existsSync(path.join(root, "next.txt")), false);
});

test("on Windows a pnpm step starts pnpm's own script, which needs no shell", (t) => {
  const root = app(t);
  const cli = path.join(root, "pnpm.cjs");
  fs.writeFileSync(cli, "");
  const env = { npm_execpath: cli, PATH: "" };
  assert.deepEqual(directWebLaunch("pnpm", ["build"], { env, cwd: root, platform: "win32" }), { command: process.execPath, args: [fs.realpathSync(cli), "build"] });
  assert.deepEqual(directWebLaunch("pnpm", ["build"], { env, cwd: root, platform: "darwin" }), { command: "pnpm", args: ["build"] });
});
