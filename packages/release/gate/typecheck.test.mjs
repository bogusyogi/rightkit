import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { tscOpens, typecheckCommand } from "./scan-steps.mjs";
import { TSC_PROJECT } from "../deterministic-scans.mjs";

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

test("tscOpens asks the compiler for the files of the same project, and an answer that is not a clean one is an error", async (t) => {
  const temp = (prefix) => { const d = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), prefix))); t.after(() => fs.rmSync(d, { recursive: true, force: true })); return d; };
  const dir = temp("rk-tsc-opens-");
  const write = (rel, text) => { fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true }); fs.writeFileSync(path.join(dir, rel), text); };
  write("packages/a/tsconfig.json", "{}\n");
  for (const name of ["b", "c"]) {
    write(`packages/${name}/package.json`, JSON.stringify({ name: `@mini/${name}`, exports: { ".": { types: "./dist/index.d.ts" } } }));
    write(`packages/${name}/src/index.ts`, `export const ${name} = 1;\n`);
  }
  const row = (cwd, project, tscWorkspace) => ({ id: "tsc:x", tool: "pnpm", args: ["exec", "tsc", "--noEmit", "-p", project], cwd, ...(tscWorkspace ? { tscWorkspace } : {}) });
  const a = row("packages/a", TSC_PROJECT, ["packages/b", "packages/c"]);
  const c = row("packages/c", "tsconfig.json");
  const calls = [];
  const compiler = (answer, listing = "") => async (tool, args, options) => {
    const project = args[args.indexOf("-p") + 1];
    calls.push({ tool, args, cwd: options.cwd, project, projectThere: fs.existsSync(path.resolve(options.cwd, project)), mapped: path.isAbsolute(project) ? Object.keys(JSON.parse(fs.readFileSync(project, "utf8")).compilerOptions.paths) : null });
    fs.writeFileSync(options.stdoutFile, listing);
    return answer;
  };
  const tmpdir = temp("rk-tsc-tmp-");
  assert.deepEqual(await tscOpens(dir, a, { spawn: compiler({ status: 0, stdout: "", stderr: "" }, "/x/one.ts\r\n/x/two.ts\n\n"), tmpdir }), { files: ["/x/one.ts", "/x/two.ts"] });
  assert.equal(calls[0].tool, a.tool);
  assert.equal(calls[0].args.at(-1), "--listFilesOnly");
  assert.equal(calls[0].args.includes(TSC_PROJECT), false);
  assert.equal(calls[0].cwd, path.join(dir, "packages/a"));
  assert.equal(calls[0].projectThere, true);
  assert.equal(path.dirname(path.dirname(calls[0].project)), fs.realpathSync.native(tmpdir));
  assert.deepEqual(calls[0].mapped, ["@mini/b", "@mini/c"], "the project maps the declared packages and no other");
  assert.deepEqual(fs.readdirSync(tmpdir), [], "nothing is left behind");
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 0, stdout: "", stderr: "" }, "/x/c.ts\n"), tmpdir }), { files: ["/x/c.ts"] });
  assert.deepEqual(calls[1].args, [...c.args, "--listFilesOnly"]);
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 1, stdout: "", stderr: "first\nerror TS5023: Unknown compiler option\n" }, "/x/c.ts\n"), tmpdir }), { error: "error TS5023: Unknown compiler option" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: null, stdout: "", stderr: "", error: new Error("spawn pnpm ENOENT") }), tmpdir }), { error: "spawn pnpm ENOENT" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 2, stdout: "", stderr: "" }), tmpdir }), { error: "exit 2" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 0, stdout: "", stderr: "", error: new Error("cancelled") }, "/x/c.ts\n"), tmpdir }), { error: "cancelled" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: async () => null, tmpdir }), { error: "exit undefined" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: async () => { throw new Error("no compiler"); }, tmpdir }), { error: "no compiler" });
  assert.deepEqual(fs.readdirSync(tmpdir), []);
});
