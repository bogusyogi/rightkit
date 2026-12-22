import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { typecheckCommand } from "./scan-steps.mjs";

// An app with a frontend in web/, a package it declares in shared/, and a folder it does not name in other/.
function app() {
  const root = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-typecheck-"))); // .native also expands a Windows short name (RUNNER~1)
  const write = (rel, text) => { fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); fs.writeFileSync(path.join(root, rel), text); };
  write("web/package.json", '{"name":"web"}\n');
  write("web/tsconfig.json", '{"compilerOptions":{"strict":true},"include":["src"]}\n');
  write("web/src/main.ts", "export const a = 1;\n");
  write("shared/index.ts", "export const b = 2;\n");
  write("other/x.ts", "export const c = 3;\n");
  execFileSync("git", ["init", "-q"], { cwd: root });
  execFileSync("git", ["add", "-A"], { cwd: root });
  return root;
}

async function run(root, argv, { status = 0, files = ["web/src/main.ts"], error } = {}) {
  const lines = [], errors = [], spawned = [];
  const spawn = async (tool, args, options) => { spawned.push([tool, ...args, options.cwd]); return error ? { error: new Error(error) } : { status, stdout: "", stderr: "" }; };
  const opens = async () => ({ files: files.map((f) => path.join(root, f)) });
  const code = await typecheckCommand(argv, { cwd: path.join(root, "web"), out: (l) => lines.push(l), err: (l) => errors.push(l), spawn, opens });
  return { code, lines, errors, spawned };
}

test("typecheck passes when tsc keeps to the paths the check names", async () => {
  const root = app();
  const r = await run(root, ["--read=web", "--read=shared"], { files: ["web/src/main.ts", "shared/index.ts", "web/node_modules/typescript/lib/lib.d.ts"] });
  assert.equal(r.code, 0, r.errors.join("\n"));
  assert.deepEqual(r.spawned, [["pnpm", "exec", "tsc", "--noEmit", "-p", "tsconfig.json", path.join(root, "web")]]);
  assert.match(r.lines.at(-1), /^typecheck web: pass, within web, shared$/);
});

test("typecheck fails when tsc opens a repository file the check does not name", async () => {
  const root = app();
  const r = await run(root, ["--read=web"], { files: ["web/src/main.ts", "other/x.ts"] });
  assert.equal(r.code, 1);
  assert.match(r.errors.join("\n"), /tsc opens 1 file\(s\) outside what the check names: other\/x\.ts/);
});

test("typecheck fails with tsc, and cannot run without it", async () => {
  const root = app();
  assert.equal((await run(root, ["--read=web"], { status: 2 })).code, 1);
  const missing = await run(root, ["--read=web"], { error: "pnpm is not installed" });
  assert.equal(missing.code, 2);
  assert.match(missing.errors.join("\n"), /could not run: pnpm is not installed/);
});

test("typecheck refuses the whole repository, a path that leaves it, and a list without its own folder", async () => {
  const root = app();
  for (const argv of [[], ["--read=."], ["--read=../web"], ["--read=web/../other"], ["web"]]) {
    assert.equal((await run(root, argv)).code, 2, argv.join(" "));
  }
  const elsewhere = await run(root, ["--read=shared"]);
  assert.equal(elsewhere.code, 1);
  assert.deepEqual(elsewhere.spawned, [], "tsc is not started");
});

test("typecheck fails before tsc when its tsconfig reaches outside what it names", async () => {
  const root = app();
  fs.writeFileSync(path.join(root, "other/base.json"), "{}\n");
  fs.writeFileSync(path.join(root, "web/tsconfig.json"), '{"extends":"../other/base.json","include":["src"]}\n');
  const r = await run(root, ["--read=web"]);
  assert.equal(r.code, 1);
  assert.match(r.errors.join("\n"), /its tsconfig reaches other\/base\.json/);
  assert.deepEqual(r.spawned, []);
});
