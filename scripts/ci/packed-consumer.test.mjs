// The install-and-import of a packed npm archive: the refusal of a dependency that is not live, the workspace neighbour of a check, and each failure named.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { consumePacked, defaultPack, defaultUnpack, liveVersion, packArgs, unpackArgs, workspaceFolderOf } from "./packed-consumer.mjs";

const made = [];
const archiveIn = (root) => { const file = path.join(root, "fx.tgz"); fs.writeFileSync(file, ""); return file; };
const tmp = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-packed-consumer-")); made.push(dir); return dir; };
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

const MANIFEST = {
  name: "@rightkit/fx", version: "1.2.3", main: "./dist/index.js", exports: { ".": "./dist/index.js" },
  dependencies: { "@rightkit/dep": "^0.1.0" },
};

/** Stand-ins: an archive that unpacks to MANIFEST, an npm that writes the installed folders, and a Node that prints one line per spec. */
function fixture({ root, live = {}, installStatus = 0, moreStatus = 0, noFolder = false, printOnly = null, installedVersion = MANIFEST.version, brokenSpec = null, manifest = MANIFEST, workspace = {}, extraFiles = {}, programStatus = 0, programOutput = "" } = {}) {
  // installStatus: the install of the archive; moreStatus: the install of the optional companions, which carry no archive; noFolder: npm installs nothing.
  // extraFiles: files the installed folder holds besides package.json and dist/index.js; programStatus and programOutput: the answer of `node --check`.
  const calls = { installs: [], packed: [], logs: [], checks: 0, checkOptions: null, programs: [] };
  const deps = {
    root,
    npm: { command: "npm", prefix: [], shell: false },
    log: (line) => calls.logs.push(line),
    unpack(archive, dir) {
      fs.mkdirSync(path.join(dir, "package", "dist"), { recursive: true });
      fs.writeFileSync(path.join(dir, "package", "package.json"), JSON.stringify(workspace[fs.existsSync(archive) && fs.readFileSync(archive, "utf8")] ?? manifest));
      fs.writeFileSync(path.join(dir, "package", "dist", "index.js"), "export {};\n");
    },
    async live(name) { return live[name] ?? true; },
    workspaceFolderOf(name) { return name === "@rightkit/dep" || workspace[name] ? path.join(root, "packages", name.split("/")[1]) : null; },
    pack(folder, out) {
      calls.packed.push(path.relative(root, folder));
      fs.mkdirSync(out, { recursive: true });
      fs.writeFileSync(path.join(out, "package.tgz"), `@rightkit/${path.basename(folder)}`);
      return path.join(out, "package.tgz");
    },
    exec(command, args, opts) {
      if (args.includes("install")) {
        calls.installs.push({ args, cwd: opts.cwd });
        const status = args.some((arg) => arg.endsWith(".tgz")) ? installStatus : moreStatus;
        if (status !== 0) return { status, output: "npm ERR! 404 boom" };
        if (noFolder) return { status: 0, output: "" };
        const dir = path.join(opts.cwd, "node_modules", "@rightkit", "fx");
        fs.mkdirSync(path.join(dir, "dist"), { recursive: true });
        fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ ...manifest, version: installedVersion }));
        fs.writeFileSync(path.join(dir, "dist", "index.js"), "export {};\n");
        for (const [rel, text] of Object.entries(extraFiles)) {
          fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
          fs.writeFileSync(path.join(dir, rel), text);
        }
        return { status: 0, output: "" };
      }
      assert.equal(command, process.execPath, "the only other runs are node --check and the import check");
      if (args[0] === "--check") {
        calls.programs.push(args[1]);
        return { status: programStatus, output: programOutput };
      }
      calls.checks += 1;
      calls.checkOptions = opts;
      const specs = JSON.parse(/const specs = (\[.*?\]);/.exec(fs.readFileSync(args[0], "utf8"))[1]);
      const shown = specs.slice(0, printOnly ?? specs.length);
      return { status: 0, output: shown.map((spec) => JSON.stringify(spec === brokenSpec ? { spec, ok: false, error: "boom" } : { spec, ok: true })).join("\n") };
    },
  };
  return { deps, calls };
}

const scratchIn = (root) => path.join(root, "scratch");

test("publish: a dependency that is not live refuses the publication, and nothing is installed", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root, live: { "@rightkit/dep": false } });
  await assert.rejects(consumePacked({ mode: "publish", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps }),
    /@rightkit\/fx needs @rightkit\/dep, which is not live \(it asks for \^0\.1\.0\)/);
  assert.equal(calls.installs.length, 0);
  assert.equal(calls.packed.length, 0, "publish never packs a neighbour");
});

test("publish: when every dependency is live, the archive itself is installed from an empty folder, and its exports are imported", async () => {
  const root = tmp();
  const archive = path.join(root, "a.tgz");
  const { deps, calls } = fixture({ root });
  const summary = await consumePacked({ mode: "publish", archive, scratch: scratchIn(root), deps });
  assert.match(summary, /^@rightkit\/fx@1\.2\.3: 1 export\(s\) imported, 0 file\(s\) only looked at, 0 program\(s\) only read, from the installed archive$/);
  assert.equal(calls.installs.length, 1);
  assert.ok(calls.installs[0].args.includes(path.resolve(archive)), "the very archive is installed");
  assert.ok(calls.installs[0].args.includes("--ignore-scripts"));
  assert.equal(calls.installs[0].cwd, path.join(scratchIn(root), "consumer"), "the install is in its own folder under the scratch folder");
  assert.equal(calls.checks, 1, "one import check ran");
});

test("check: a dependency that is not live is packed from the workspace, installed with the archive, and named in the log", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root, live: { "@rightkit/dep": false } });
  await consumePacked({ mode: "check", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps });
  assert.deepEqual(calls.packed, [path.join("packages", "dep")]);
  assert.equal(calls.installs.length, 1);
  assert.ok(calls.installs[0].args.some((arg) => arg.endsWith(path.join("neighbour-0", "package.tgz"))), "the neighbour is installed from its packed archive");
  assert.ok(calls.logs.some((line) => line.startsWith("@rightkit/dep is not live: taken from the workspace (packages/dep)")), "the neighbour is named");
});

test("check: a dependency that is not live and not in the workspace refuses the check", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root, live: { "@rightkit/dep": false } });
  deps.workspaceFolderOf = () => null;
  await assert.rejects(consumePacked({ mode: "check", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps }),
    /needs @rightkit\/dep, which is not live and is not in the workspace/);
  assert.equal(calls.installs.length, 0);
});

test("a failed install, a version that is not the packed one, and an export that does not import are each named", async () => {
  const root = tmp();
  const archive = path.join(root, "a.tgz");
  await assert.rejects(consumePacked({ mode: "publish", archive, scratch: scratchIn(root), deps: fixture({ root, installStatus: 1 }).deps }),
    /npm install of the packed archive failed: npm ERR! 404 boom/);
  const root2 = tmp();
  await assert.rejects(consumePacked({ mode: "publish", archive, scratch: scratchIn(root2), deps: fixture({ root: root2, installedVersion: "1.2.2" }).deps }),
    /installed 1\.2\.2, not the packed 1\.2\.3/);
  const root3 = tmp();
  await assert.rejects(consumePacked({ mode: "publish", archive, scratch: scratchIn(root3), deps: fixture({ root: root3, brokenSpec: "@rightkit/fx" }).deps }),
    /import of @rightkit\/fx failed: boom/);
});

test("a missing declared file is named; a scratch folder with a consumer in it is refused; an unknown mode is refused", async () => {
  const root = tmp();
  const archive = path.join(root, "a.tgz");
  const manifest = { ...MANIFEST, exports: { ".": "./dist/index.js", "./gone": "./dist/gone.js" } };
  const { deps } = fixture({ root, manifest });
  await assert.rejects(consumePacked({ mode: "publish", archive, scratch: scratchIn(root), deps }), /missing file\(s\): dist\/gone\.js/);
  const again = fixture({ root }).deps;
  fs.mkdirSync(path.join(scratchIn(root), "consumer"), { recursive: true });
  await assert.rejects(consumePacked({ mode: "publish", archive, scratch: scratchIn(root), deps: again }), /already has a consumer folder/);
  await assert.rejects(consumePacked({ mode: "ship", archive, scratch: path.join(root, "x"), deps: fixture({ root }).deps }), /unknown mode "ship"/);
});

test("liveVersion: a version npm shows is live; E404 and an empty answer are not; any other failure is an error", async () => {
  const npm = { command: "npm", prefix: [], shell: false };
  const answer = (status, output) => () => ({ status, output });
  assert.equal(await liveVersion("@rightkit/dep", "^0.1.0", answer(0, "0.1.4\n"), npm, "/x"), true);
  assert.equal(await liveVersion("@rightkit/dep", "^0.1.0", answer(1, "npm ERR! code E404"), npm, "/x"), false);
  assert.equal(await liveVersion("@rightkit/dep", "^0.1.0", answer(0, ""), npm, "/x"), false);
  await assert.rejects(liveVersion("@rightkit/dep", "^0.1.0", answer(1, "ENOTFOUND registry"), npm, "/x"), /npm view @rightkit\/dep@\^0\.1\.0 failed/);
});

test("an optional companion is installed after the package, by its range, and one that is not live comes from the workspace", async () => {
  const root = tmp();
  const manifest = { ...MANIFEST, dependencies: {}, peerDependencies: { react: ">=18 <21", "@rightkit/dep": "^0.1.0", needed: "1" }, peerDependenciesMeta: { react: { optional: true }, "@rightkit/dep": { optional: true } } };
  const { deps, calls } = fixture({ root, manifest, live: { "@rightkit/dep": false } });
  await consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps });
  assert.equal(calls.installs.length, 2, "the package first, its companions after it");
  assert.ok(!calls.installs[0].args.some((arg) => /react/.test(arg)), "the package installs without its companions");
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(calls.installs[1].cwd, "package.json"), "utf8")).dependencies, { react: ">=18 <21" }, "a range goes through package.json, never through a shell");
  assert.deepEqual(calls.packed, [path.join("packages", "dep")]);
});

test("a package without optional companions is installed once", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root });
  await consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps });
  assert.equal(calls.installs.length, 1);
});

const COMPANIONS = { ...MANIFEST, dependencies: {}, peerDependencies: { react: ">=18 <21" }, peerDependenciesMeta: { react: { optional: true } } };

test("a failed install of the optional companions is named, and the publication stops", async () => {
  const root = tmp();
  const { deps } = fixture({ root, manifest: COMPANIONS, moreStatus: 1 });
  await assert.rejects(consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps }), /optional companions \(react\) failed/);
});

test("a package whose installed folder is missing is named before anything is imported", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root, noFolder: true });
  await assert.rejects(consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps }), /@rightkit\/fx is not in the installed folder/);
  assert.equal(calls.checks, 0, "no import runs");
});

test("a skipImport entry that the package does not export is named as a problem, and the check stops", async () => {
  const root = tmp();
  const manifest = { ...MANIFEST, rightkit: { publishCheck: { skipImport: ["./nope"] } } };
  const { deps } = fixture({ root, manifest });
  await assert.rejects(consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps }), /skipImport names \.\/nope, which package\.json does not export/);
});

test("the import check must print one result per export, and a short answer is named with its count", async () => {
  const root = tmp();
  const { deps } = fixture({ root, printOnly: 0 });
  await assert.rejects(consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps }), /the import check stopped before @rightkit\/fx, the first export without a result \(0 of 1 printed\)/);
});

// A package with a stylesheet export (only looked at) and a bin command that is also an export (only read with node --check).
const WITH_SURFACE = { ...MANIFEST, bin: { fx: "./cli/fx.mjs" }, exports: { ".": "./dist/index.js", "./styles.css": "./dist/styles.css", "./cli/fx.mjs": "./cli/fx.mjs" } };
const SURFACE_FILES = { "dist/styles.css": "a {}\n", "cli/fx.mjs": "console.log(1);\n" };

test("a stylesheet is only looked at and a bin command is only read: neither is imported, and the summary counts them", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root, manifest: WITH_SURFACE, extraFiles: SURFACE_FILES });
  const summary = await consumePacked({ mode: "publish", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps });
  assert.match(summary, /^@rightkit\/fx@1\.2\.3: 1 export\(s\) imported, 1 file\(s\) only looked at, 1 program\(s\) only read, from the installed archive$/);
  assert.equal(calls.checks, 1, "one import check ran, for the one export");
  assert.equal(calls.programs.length, 1);
  assert.ok(calls.programs[0].endsWith(path.join("node_modules", "@rightkit", "fx", "cli", "fx.mjs")), "the command is the program read");
});

test("a missing stylesheet is red and named", async () => {
  const root = tmp();
  const { deps } = fixture({ root, manifest: WITH_SURFACE, extraFiles: { "cli/fx.mjs": "x\n" } });
  await assert.rejects(consumePacked({ mode: "publish", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps }), /missing file\(s\): dist\/styles\.css/);
});

test("an empty stylesheet is red and named", async () => {
  const root = tmp();
  const { deps } = fixture({ root, manifest: WITH_SURFACE, extraFiles: { "dist/styles.css": "", "cli/fx.mjs": "x\n" } });
  await assert.rejects(consumePacked({ mode: "publish", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps }), /empty file\(s\): dist\/styles\.css/);
});

test("a bin command with a syntax error is red and named, and the import check does not run it", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root, manifest: WITH_SURFACE, extraFiles: SURFACE_FILES, programStatus: 1, programOutput: "SyntaxError: Unexpected token ')'" });
  await assert.rejects(consumePacked({ mode: "publish", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps }), /cli\/fx\.mjs is not valid JavaScript \(node --check\): SyntaxError: Unexpected token/);
  assert.equal(calls.programs.length, 1, "the program was read");
});

test("a module that ends the process is named: the first export without a result", async () => {
  const root = tmp();
  const manifest = { ...MANIFEST, exports: { ".": "./dist/index.js", "./b": "./dist/b.js" } };
  const { deps } = fixture({ root, manifest, extraFiles: { "dist/b.js": "export {};\n" }, printOnly: 1 });
  await assert.rejects(consumePacked({ mode: "check", archive: path.join(root, "a.tgz"), scratch: scratchIn(root), deps }), /stopped before @rightkit\/fx\/b, the first export without a result \(1 of 2 printed\)/);
});

test("the import check runs without a shell, and the consumer folder says what it is", async () => {
  const root = tmp();
  const { deps, calls } = fixture({ root });
  await consumePacked({ mode: "check", archive: path.join(root, "package.tgz"), scratch: scratchIn(root), deps });
  assert.equal(calls.checkOptions.shell, false, "a file path with spaces is never read by a shell");
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(scratchIn(root), "consumer", "package.json"), "utf8")), { name: "packed-consumer", version: "0.0.0", private: true });
});

test("a workspace folder is the packages folder that holds the package's name; none is null", () => {
  const root = tmp();
  fs.mkdirSync(path.join(root, "packages", "notes"), { recursive: true });
  fs.writeFileSync(path.join(root, "packages", "notes", "README.md"), "not a package\n");
  fs.mkdirSync(path.join(root, "packages", "dep"), { recursive: true });
  fs.writeFileSync(path.join(root, "packages", "dep", "package.json"), JSON.stringify({ name: "@rightkit/dep" }));
  fs.mkdirSync(path.join(root, "packages", "other"), { recursive: true });
  fs.writeFileSync(path.join(root, "packages", "other", "package.json"), JSON.stringify({ name: "@rightkit/other" }));
  assert.equal(workspaceFolderOf("@rightkit/dep", root), path.join(root, "packages", "dep"));
  assert.equal(workspaceFolderOf("@rightkit/missing", root), null, "a name no package has is null");
  assert.equal(workspaceFolderOf("@rightkit/dep", tmp()), null, "a checkout with no packages folder has none");
});

test("unpacking makes the folders it needs, and an archive that does not unpack is named", () => {
  const root = tmp();
  fs.mkdirSync(path.join(root, "src", "package"), { recursive: true });
  fs.writeFileSync(path.join(root, "src", "package", "package.json"), "{}\n");
  const archive = path.join(root, "p.tgz");
  assert.equal(spawnSync("tar", ["-czf", archive, "-C", path.join(root, "src"), "package"]).status, 0);
  const dir = path.join(root, "new", "deeper", "unpacked");
  defaultUnpack(archive, dir);
  assert.ok(fs.existsSync(path.join(dir, "package", "package.json")));
  assert.throws(() => defaultUnpack(path.join(root, "absent.tgz"), path.join(root, "other")), /could not unpack/);
});

test("packing a neighbour runs pack-npm.sh with PINS_CHECK=true, and a failed pack is named", () => {
  const root = tmp();
  const folder = path.join(root, "packages", "dep");
  const out = path.join(root, "neighbour-0");
  const calls = [];
  const passing = (command, args, options) => {
    calls.push({ command, args, options });
    return { status: 0, output: "" };
  };
  assert.equal(defaultPack(folder, out, passing), path.join(out, "package.tgz"));
  assert.equal(calls[0].command, "bash");
  assert.equal(calls[0].args[0], "scripts/ci/pack-npm.sh");
  assert.equal(calls[0].args[2], out.split(path.sep).join("/"));
  assert.equal(calls[0].options.env.PINS_CHECK, "true", "a neighbour is packed for a check only");
  assert.throws(() => defaultPack(folder, out, () => ({ status: 1, output: "pins missing" })), /could not pack/);
});

test("packing hands pack-npm.sh forward slashes: the folder relative to the checkout, and the output folder", () => {
  const calls = [];
  const passing = (command, args) => { calls.push({ command, args }); return { status: 0, output: "" }; };
  const out = path.join(os.tmpdir(), "rk-packed-consumer-out");
  assert.equal(defaultPack(path.join(fileURLToPath(new URL("../../packages/legal", import.meta.url))), out, passing), path.join(out, "package.tgz"));
  assert.equal(calls[0].args[1], "packages/legal");
  assert.equal(calls[0].args[2], out.split(path.sep).join("/"));
});

test("on Windows: a packed folder is forward-slashed and relative to the checkout; a folder on another drive is refused", () => {
  const root = "D:\\claude\\rustright";
  assert.deepEqual(packArgs("D:\\claude\\rustright\\packages\\legal", "D:\\scratch\\neighbour-0", root, path.win32), { folder: "packages/legal", out: "D:/scratch/neighbour-0" });
  assert.throws(() => packArgs("E:\\elsewhere\\legal", "D:\\scratch\\neighbour-0", root, path.win32), /not on the checkout's drive/);
});

test("on Windows: tar runs in the archive's folder and is given the name and the folder relative to it, with no drive letter; another drive is refused", () => {
  assert.deepEqual(unpackArgs("D:\\scratch\\a\\package.tgz", "D:\\scratch\\a\\unpacked", path.win32), { cwd: "D:\\scratch\\a", name: "package.tgz", to: "unpacked" });
  assert.deepEqual(unpackArgs("D:\\scratch\\neighbour-0\\package.tgz", "D:\\scratch\\opened-0", path.win32), { cwd: "D:\\scratch\\neighbour-0", name: "package.tgz", to: "../opened-0" });
  assert.deepEqual(unpackArgs("D:\\scratch\\a\\package.tgz", "D:\\scratch\\a", path.win32).to, ".");
  assert.throws(() => unpackArgs("D:\\scratch\\a\\package.tgz", "E:\\unpacked", path.win32), /not on the archive's drive/);
});

test("the command exits 1 with the reason on stderr when its mode is unknown", () => {
  const script = fileURLToPath(new URL("./packed-consumer.mjs", import.meta.url));
  const run = spawnSync(process.execPath, [script, "bogus", "a.tgz", "scratch"], { encoding: "utf8" });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /unknown mode "bogus"/);
});

test("a neighbour's own neighbours that are not live come from the workspace too, each once, even when they need each other", async () => {
  const root = tmp();
  const workspace = {
    "@rightkit/dep": { name: "@rightkit/dep", version: "0.1.0", dependencies: { "@rightkit/deep": "^0.3.3" } },
    "@rightkit/deep": { name: "@rightkit/deep", version: "0.3.3", dependencies: { "@rightkit/dep": "^0.1.0" }, peerDependencies: { "@rightkit/peer": "^0.9.0", "@rightkit/maybe": "^1.0.0" }, peerDependenciesMeta: { "@rightkit/maybe": { optional: true } } },
    "@rightkit/peer": { name: "@rightkit/peer", version: "0.9.2" },
  };
  const live = { "@rightkit/dep": false, "@rightkit/deep": false, "@rightkit/peer": false, "@rightkit/maybe": false };
  const { deps, calls } = fixture({ root, live, workspace });
  await consumePacked({ mode: "check", archive: archiveIn(root), scratch: path.join(root, "scratch"), deps });
  assert.deepEqual(calls.packed.map((folder) => path.basename(folder)), ["dep", "deep", "peer"], "an optional companion of a neighbour is not needed");
  assert.equal(calls.installs[0].args.filter((arg) => arg.endsWith(".tgz")).length, 4, "all are installed with the package in one step");
});

test("a peer the package requires and npm would install must be live to publish", async () => {
  const root = tmp();
  const manifest = { ...MANIFEST, dependencies: {}, peerDependencies: { "@rightkit/peer": "^0.9.0" } };
  const { deps } = fixture({ root, live: { "@rightkit/peer": false }, manifest });
  await assert.rejects(consumePacked({ mode: "publish", archive: archiveIn(root), scratch: path.join(root, "scratch"), deps }), /needs @rightkit\/peer, which is not live/);
});
