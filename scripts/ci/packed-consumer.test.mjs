// The install-and-import of a packed npm archive: the refusal of a dependency that is not live, the workspace neighbour of a check, and each failure named.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { consumePacked, liveVersion } from "./packed-consumer.mjs";

const made = [];
const tmp = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-packed-consumer-")); made.push(dir); return dir; };
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

const MANIFEST = {
  name: "@rightkit/fx", version: "1.2.3", main: "./dist/index.js", exports: { ".": "./dist/index.js" },
  dependencies: { "@rightkit/dep": "^0.1.0" },
};

/** Stand-ins: an archive that unpacks to MANIFEST, an npm that writes the installed folders, and a Node that prints one line per spec. */
function fixture({ root, live = {}, installStatus = 0, installedVersion = MANIFEST.version, brokenSpec = null, manifest = MANIFEST } = {}) {
  const calls = { installs: [], packed: [], logs: [], checks: 0 };
  const deps = {
    root,
    npm: { command: "npm", prefix: [], shell: false },
    log: (line) => calls.logs.push(line),
    unpack(archive, dir) {
      fs.mkdirSync(path.join(dir, "package", "dist"), { recursive: true });
      fs.writeFileSync(path.join(dir, "package", "package.json"), JSON.stringify(manifest));
      fs.writeFileSync(path.join(dir, "package", "dist", "index.js"), "export {};\n");
    },
    async live(name) { return live[name] ?? true; },
    workspaceFolderOf(name) { return name === "@rightkit/dep" ? path.join(root, "packages", "dep") : null; },
    pack(folder, out) {
      calls.packed.push(path.relative(root, folder));
      fs.mkdirSync(out, { recursive: true });
      fs.writeFileSync(path.join(out, "package.tgz"), "");
      return path.join(out, "package.tgz");
    },
    exec(command, args, opts) {
      if (args.includes("install")) {
        calls.installs.push({ args, cwd: opts.cwd });
        if (installStatus !== 0) return { status: installStatus, output: "npm ERR! 404 boom" };
        const dir = path.join(opts.cwd, "node_modules", "@rightkit", "fx");
        fs.mkdirSync(path.join(dir, "dist"), { recursive: true });
        fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ ...manifest, version: installedVersion }));
        fs.writeFileSync(path.join(dir, "dist", "index.js"), "export {};\n");
        return { status: 0, output: "" };
      }
      assert.equal(command, process.execPath, "the only other run is the import check");
      calls.checks += 1;
      const specs = JSON.parse(/const specs = (\[.*?\]);/.exec(fs.readFileSync(args[0], "utf8"))[1]);
      return { status: 0, output: specs.map((spec) => JSON.stringify(spec === brokenSpec ? { spec, ok: false, error: "boom" } : { spec, ok: true })).join("\n") };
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
  assert.match(summary, /^@rightkit\/fx@1\.2\.3: 1 export\(s\) import from the installed archive$/);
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
